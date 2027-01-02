//! An index of compiled path rules by the literal directory of each pattern.
//!
//! A monorepo gives each workspace its own copy of the plugin rules, with the
//! workspace path as prefix (`packages/web/app/**/page.tsx`). A module in one
//! workspace can only match the rules of its own directory chain, so the
//! index tests a path only against those rules, not against the rules of
//! every workspace (issue #5196).

use super::{CompiledPathRule, IndexGlob, PathRule, PrefixGlobIndex, RuleExcludes};

/// Compiled path rules, each with a value. A glob index finds the rules whose
/// include glob matches a path, and the excludes of the rule then apply.
///
/// [`Self::matching`] gives the same values in the same order as a test of
/// each rule in sequence.
#[derive(Debug, Clone)]
pub struct PathRuleIndex<T> {
    rules: Vec<(RuleExcludes, T)>,
    includes: PrefixGlobIndex,
}

impl<T> Default for PathRuleIndex<T> {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            includes: PrefixGlobIndex::default(),
        }
    }
}

impl<T> PathRuleIndex<T> {
    /// Compile each rule and index it. A rule with an invalid glob matches no
    /// file, so the index drops it.
    pub fn build<'r>(rules: impl IntoIterator<Item = (&'r PathRule, T)>, rule_kind: &str) -> Self {
        let mut compiled_rules = Vec::new();
        let mut globs = Vec::new();
        let mut excludes = super::ExcludeCache::default();
        for (rule, value) in rules {
            let Some(compiled) =
                CompiledPathRule::for_entry_rule_cached(rule, rule_kind, &mut excludes)
            else {
                continue;
            };
            compiled_rules.push((compiled.into_excludes(), value));
            // The same text and options as the include of the compiled rule,
            // so an index hit proves the include match.
            globs.push(IndexGlob {
                text: rule.pattern.clone(),
                empty_alternates: true,
            });
        }
        Self {
            rules: compiled_rules,
            includes: PrefixGlobIndex::build(globs, rule_kind),
        }
    }

    /// Whether the index holds no rule.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The values of the rules that match the project-relative `path`, in the
    /// order of [`Self::build`].
    pub fn matching(&self, path: &str) -> Vec<&T> {
        if self.rules.is_empty() {
            return Vec::new();
        }
        self.includes
            .matches(path)
            .into_iter()
            .filter_map(|position| {
                let (excludes, value) = &self.rules[position];
                (!excludes.is_excluded(path)).then_some(value)
            })
            .collect()
    }

    /// Whether a rule matches the project-relative `path`.
    pub fn any_match(&self, path: &str) -> bool {
        !self.rules.is_empty()
            && self
                .includes
                .matches(path)
                .into_iter()
                .any(|position| !self.rules[position].0.is_excluded(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(patterns: &[&str]) -> (Vec<PathRule>, PathRuleIndex<usize>) {
        let rules: Vec<PathRule> = patterns.iter().map(|p| PathRule::new(*p)).collect();
        let index = PathRuleIndex::build(rules.iter().zip(0..), "test pattern");
        (rules, index)
    }

    /// The order and result of a test of each rule in sequence.
    fn linear(rules: &[PathRule], path: &str) -> Vec<usize> {
        rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| {
                CompiledPathRule::for_used_export_rule(rule, "test pattern")
                    .is_some_and(|compiled| compiled.matches(path))
            })
            .map(|(position, _)| position)
            .collect()
    }

    #[test]
    fn matches_the_same_rules_in_the_same_order_as_a_linear_scan() {
        let patterns = [
            "**/*.ts",
            "packages/a/src/**",
            "packages/b/src/**/*.ts",
            "packages/a/src/m1.ts",
            "packages/*/src/m1.ts",
            "packages/{a,b}/src/*.ts",
            "packages/a/**",
            "src/**",
            "packages/a/src/[",
            "packages/a/src/m?.ts",
            "packages/ab/src/**",
            "/abs/x/*.ts",
            "/*.ts",
            "./src/x.ts",
            "packages/a/../a/src/m1.ts",
            "packages//a/src/m1.ts",
            "packages\\a/src/m1.ts",
            "packages/a/**/",
        ];
        let (mut rules, _) = index(&patterns);
        rules.push(
            PathRule::new("packages/a/src/*.ts").with_excluded_globs(["packages/a/src/m1.ts"]),
        );
        let index = PathRuleIndex::build(rules.iter().zip(0..), "test pattern");
        for path in [
            "/abs/x/a.ts",
            "/root.ts",
            "./src/x.ts",
            "packages/a/src/m2.ts",
            "packages//a/src/m1.ts",
            "packages/a/src/m1.ts",
            "packages/b/src/m1.ts",
            "packages/ab/src/m1.ts",
            "packages/a",
            "packages/a/src",
            "src",
            "src/x.ts",
            "root.ts",
            "",
        ] {
            let found: Vec<usize> = index.matching(path).into_iter().copied().collect();
            assert_eq!(found, linear(&rules, path), "path {path}");
            assert_eq!(index.any_match(path), !found.is_empty(), "path {path}");
        }
    }

    #[test]
    fn a_module_only_meets_the_rules_of_its_own_workspace() {
        let patterns: Vec<String> = (0..50)
            .map(|w| format!("packages/pkg{w:02}/app/**/page.tsx"))
            .collect();
        let refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
        let (_, index) = index(&refs);
        assert!(index.matching("packages/pkg07/src/m.ts").is_empty());
        let found: Vec<usize> = index
            .matching("packages/pkg07/app/x/page.tsx")
            .into_iter()
            .copied()
            .collect();
        assert_eq!(found, vec![7]);
    }

    /// Issue #5196: checking one page and one regular module per workspace must
    /// scale linearly with workspace count. Putting all workspace rules in one
    /// unsplit set multiplies glob evaluations by 16 when workspaces quadruple.
    #[test]
    fn workspace_used_export_lookups_scale_linearly_with_workspace_count() {
        let measure = |workspaces: usize| -> usize {
            let patterns: Vec<String> = (0..workspaces)
                .flat_map(|w| {
                    [
                        format!("packages/pkg{w:03}/app/**/page.tsx"),
                        format!("packages/pkg{w:03}/app/**/layout.tsx"),
                        format!("packages/pkg{w:03}/pages/**/*.tsx"),
                    ]
                })
                .collect();
            let refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
            let (_, index) = index(&refs);

            let before = super::super::prefix_glob_index::glob_evals_for_test();
            for w in 0..workspaces {
                let page = format!("packages/pkg{w:03}/app/home/page.tsx");
                let found: Vec<usize> = index.matching(&page).into_iter().copied().collect();
                assert_eq!(found, vec![w * 3], "page match for workspace {w}");

                let util = format!("packages/pkg{w:03}/src/util.ts");
                assert!(
                    index.matching(&util).is_empty(),
                    "regular module must not match page rules in workspace {w}"
                );
            }
            super::super::prefix_glob_index::glob_evals_for_test() - before
        };

        let small = measure(20);
        let large = measure(80);
        // Linear work grows by 4, quadratic work by 16.
        assert!(
            small > 0 && large <= 5 * small,
            "workspace rule lookup work grew super-linearly: {small} -> {large} glob evaluations"
        );
    }

    #[cfg(windows)]
    #[test]
    fn looks_up_a_path_with_backslashes_on_windows() {
        let (rules, index) = index(&["packages/a/src/**", "packages/b/**"]);
        let path = "packages\\a\\src\\m1.ts";
        let found: Vec<usize> = index.matching(path).into_iter().copied().collect();
        assert_eq!(found, linear(&rules, path));
        assert_eq!(found, vec![0]);
    }

    /// The glob index matches the include glob of a rule, and the excludes
    /// of the rule still apply.
    #[test]
    fn a_lookup_applies_the_excludes_of_an_index_hit() {
        let rules = [
            PathRule::new("packages/a/src/**/*.ts").with_excluded_globs(["packages/a/src/gen/**"]),
            PathRule::new("packages/b/src/**/*.ts"),
        ];
        let index = PathRuleIndex::build(rules.iter().zip(0..), "test pattern");

        let found: Vec<usize> = index
            .matching("packages/a/src/x.ts")
            .into_iter()
            .copied()
            .collect();
        assert_eq!(found, vec![0]);
        assert!(index.matching("packages/a/src/gen/x.ts").is_empty());
        assert!(!index.any_match("packages/a/src/gen/x.ts"));
        assert!(index.any_match("packages/b/src/y.ts"));
    }

    #[test]
    fn drops_invalid_globs() {
        let (_, index) = index(&["src/["]);
        assert!(index.is_empty());
    }
}
