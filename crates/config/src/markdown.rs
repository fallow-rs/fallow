//! Package scopes and dialects for Markdown sources that plugins declare.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fallow_types::discover::MarkdownDialect;

use crate::{PathMatcher, ResolvedConfig};

/// A Markdown glob relative to the package that enabled the plugin.
#[derive(Clone, Debug)]
pub struct MarkdownRule {
    /// Absolute package directory.
    pub root: PathBuf,
    /// Compiled package-relative glob.
    pub matcher: PathMatcher,
    /// Syntax of the page.
    pub dialect: MarkdownDialect,
    /// Plugin that declares the page as an entry point.
    pub plugin: &'static str,
}

/// The same rules select files for discovery, extraction and duplication.
#[derive(Clone, Debug, Default)]
pub struct MarkdownSources(Arc<[MarkdownRule]>);

impl MarkdownSources {
    /// The nearest package takes precedence. Ties follow registry order.
    #[must_use]
    pub fn rule(&self, path: &Path) -> Option<&MarkdownRule> {
        if self.0.is_empty() || path.extension()? != "md" {
            return None;
        }
        self.0.iter().find(|rule| {
            path.strip_prefix(&rule.root)
                .is_ok_and(|relative| rule.matcher.is_match(relative))
        })
    }

    /// The syntax of a declared Markdown page.
    #[must_use]
    pub fn dialect(&self, path: &Path) -> Option<MarkdownDialect> {
        self.rule(path).map(|rule| rule.dialect)
    }

    /// Whether the project has no Markdown sources.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Cache identity of the package roots, globs, dialects and plugins.
    #[must_use]
    pub fn cache_key(&self, root: &Path) -> u64 {
        if self.is_empty() {
            return 0;
        }
        let mut hash = rustc_hash::FxHasher::default();
        for rule in self.0.iter() {
            rule.root
                .strip_prefix(root)
                .unwrap_or(&rule.root)
                .hash(&mut hash);
            rule.matcher.glob().glob().hash(&mut hash);
            rule.dialect.hash(&mut hash);
            rule.plugin.hash(&mut hash);
        }
        hash.finish()
    }
}

impl ResolvedConfig {
    /// Set the rules before the walk. The parse and graph caches both use this key.
    pub fn set_markdown_sources(&mut self, mut rules: Vec<MarkdownRule>) {
        rules.sort_by_key(|rule| std::cmp::Reverse(rule.root.components().count()));
        self.cache_config_hash ^= self.markdown_sources.cache_key(&self.root);
        self.markdown_sources = MarkdownSources(rules.into());
        self.cache_config_hash ^= self.markdown_sources.cache_key(&self.root);
        self.duplication.markdown_sources = self.markdown_sources.clone();
    }
}
