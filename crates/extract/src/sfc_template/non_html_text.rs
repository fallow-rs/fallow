//! Binding reads in a Vue template of another language than HTML.

use fallow_types::extract::MemberAccess;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::template_usage::TemplateUsage;

/// The words of a template in another language (`lang="pug"`). The scan does
/// not parse such a template, but each binding that it reads is in its text.
pub(super) struct NonHtmlTemplateText {
    /// Each word in the form of [`fold_template_word`]. A kebab-case word is
    /// here as one word, and as its parts (`count-offset` can subtract).
    words: FxHashMap<String, TemplateWordUse>,
    /// The template loads text from another file, so `words` is incomplete.
    loads_other_text: bool,
}

/// How the template text uses one word.
#[derive(Default)]
struct TemplateWordUse {
    /// The word occurs without a `.member` after it.
    bare: bool,
    /// Each `member` of `word.member` and `word?.member`.
    members: FxHashSet<String>,
}

impl NonHtmlTemplateText {
    /// `has_src` tells that the open tag loads the template from another file.
    pub(super) fn new(source: &str, body_ranges: &[(usize, usize)], has_src: bool) -> Self {
        let bodies = || body_ranges.iter().map(|&(start, end)| &source[start..end]);
        let mut text = Self {
            words: FxHashMap::default(),
            loads_other_text: has_src || bodies().flat_map(str::lines).any(loads_a_pug_file),
        };
        for body in bodies() {
            text.push_words(body);
        }
        text
    }

    fn push_words(&mut self, body: &str) {
        let mut rest = body;
        while let Some(start) = rest.find(is_template_word_char) {
            rest = &rest[start..];
            let end = rest
                .find(|c| !is_template_word_char(c))
                .unwrap_or(rest.len());
            let word = &rest[..end];
            rest = &rest[end..];
            let member = member_after_word(rest);
            if let Some((parts, last)) = word.rsplit_once('-') {
                self.push_word(word, None);
                for part in parts.split('-') {
                    self.push_word(part, None);
                }
                self.push_word(last, member);
            } else {
                self.push_word(word, member);
            }
        }
    }

    fn push_word(&mut self, word: &str, member: Option<&str>) {
        let word_use = self.words.entry(fold_template_word(word)).or_default();
        match member {
            Some(member) => {
                word_use.members.insert(member.to_string());
            }
            None => word_use.bare = true,
        }
    }

    /// Credit `object` with what the text reads from `binding`. Return whether
    /// the template can read the binding.
    fn credit(&self, binding: &str, object: &str, usage: &mut TemplateUsage) -> bool {
        let word_use = self.words.get(&fold_template_word(binding));
        if self.loads_other_text || word_use.is_some_and(|word_use| word_use.bare) {
            usage.whole_object_uses.push(object.to_string());
            return true;
        }
        let Some(word_use) = word_use else {
            return false;
        };
        let mut members: Vec<&String> = word_use.members.iter().collect();
        members.sort_unstable();
        usage
            .member_accesses
            .extend(members.into_iter().map(|member| MemberAccess {
                object: object.to_string(),
                member: member.clone(),
            }));
        true
    }
}

fn is_template_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '-')
}

/// The `member` of `.member` or `?.member` at the start of `rest`.
fn member_after_word(rest: &str) -> Option<&str> {
    let member = rest.strip_prefix("?.").or_else(|| rest.strip_prefix('.'))?;
    let end = member
        .find(|c: char| !is_template_word_char(c) || c == '-')
        .unwrap_or(member.len());
    (end > 0).then(|| &member[..end])
}

/// Whether a Pug line loads the text of another file.
fn loads_a_pug_file(line: &str) -> bool {
    let line = line.trim_start();
    ["include ", "include:", "extends "]
        .iter()
        .any(|directive| line.starts_with(directive))
}

/// Fold `user-card`, `userCard` and `UserCard` to one form. Vue resolves a
/// component, a directive and a prop from its kebab-case name.
fn fold_template_word(word: &str) -> String {
    word.chars()
        .filter(|c| *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

/// Credit each binding that the text of a template in another language names.
pub(super) fn credit_bindings_in_text(
    text: &NonHtmlTemplateText,
    imported_bindings: &FxHashSet<String>,
    bound_targets: &FxHashMap<String, String>,
    usage: &mut TemplateUsage,
) {
    let mut imported: Vec<&String> = imported_bindings.iter().collect();
    imported.sort_unstable();
    for binding in imported {
        if text.credit(binding, binding, usage) {
            usage.used_bindings.insert(binding.clone());
        }
    }
    let mut bound: Vec<(&String, &String)> = bound_targets.iter().collect();
    bound.sort_unstable();
    for (local, target) in bound {
        text.credit(local, target, usage);
    }
}
