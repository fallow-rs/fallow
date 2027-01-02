//! An index of plugin globs by the literal directory prefix of each glob,
//! with one compiled glob set for each distinct glob list.

use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

#[cfg(test)]
std::thread_local! {
    static GLOB_EVALS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn glob_evals_for_test() -> usize {
    GLOB_EVALS.with(std::cell::Cell::get)
}

/// A glob before the index compiles it.
pub struct IndexGlob {
    /// The glob text, relative to the project root.
    pub text: String,
    /// Whether an empty alternative such as `{,m}js` matches the empty text.
    pub empty_alternates: bool,
}

impl IndexGlob {
    fn compile(text: &str, empty_alternates: bool) -> Result<globset::Glob, globset::Error> {
        globset::GlobBuilder::new(text)
            .literal_separator(true)
            .empty_alternates(empty_alternates)
            .build()
    }
}

/// Plugin globs, grouped by the literal directory prefix of each glob.
///
/// Plugins of a workspace package give globs with the package directory as
/// prefix. One glob set for all globs of a large monorepo exceeds the NFA size
/// limit of `globset`, and then no glob of the set applies. A set per prefix
/// stays small, and a file is matched only against the groups of its
/// ancestor directories.
///
/// A group matches the path below its prefix against the globs without the
/// prefix. The workspaces of a monorepo mostly give the same globs, so groups
/// with the same globs share one compiled set.
#[derive(Debug, Clone, Default)]
pub struct PrefixGlobIndex {
    groups: FxHashMap<String, PrefixGroup>,
}

/// The globs of one prefix: a compiled set that groups can share, and the
/// rule position of each glob of the set.
#[derive(Debug, Clone)]
struct PrefixGroup {
    chunks: Arc<[GlobChunk]>,
    rule_indexes: Vec<usize>,
}

/// One compiled glob set and the position of each of its globs in the member
/// list of a group.
#[derive(Debug)]
struct GlobChunk {
    set: globset::GlobSet,
    members: Vec<usize>,
}

/// A suffix has the same matcher in every workspace. Entry and support rules
/// can differ on empty alternatives even when the pattern text is identical.
#[derive(Default)]
struct GlobCache<'a> {
    ids: FxHashMap<(&'a str, bool), usize>,
    globs: Vec<globset::Glob>,
}

impl<'a> GlobCache<'a> {
    fn intern(&mut self, text: &'a str, empty_alternates: bool) -> Result<usize, globset::Error> {
        let key = (text, empty_alternates);
        if let Some(&id) = self.ids.get(&key) {
            return Ok(id);
        }
        let glob = IndexGlob::compile(text, empty_alternates)?;
        let id = self.globs.len();
        self.globs.push(glob);
        self.ids.insert(key, id);
        Ok(id)
    }
}

impl PrefixGlobIndex {
    /// Index `globs`. [`Self::matches`] gives the position of each glob in
    /// this list. A glob that does not compile matches no path, and a
    /// warning names it as a `rule_kind`.
    pub fn build(globs: Vec<IndexGlob>, rule_kind: &str) -> Self {
        let mut cache = GlobCache::default();
        let mut grouped: FxHashMap<&str, Vec<(usize, usize)>> = FxHashMap::default();
        for (idx, glob) in globs.iter().enumerate() {
            if let Some((prefix, id)) = Self::split_prefix(glob, rule_kind, &mut cache) {
                grouped.entry(prefix).or_default().push((id, idx));
            }
        }
        // Canonical order lets different rule orders share a set. Each prefix
        // keeps its original rule positions, and matches return in rule order.
        let mut sets: FxHashMap<Vec<usize>, Vec<(String, Vec<usize>)>> = FxHashMap::default();
        for (prefix, mut rules) in grouped {
            rules.sort_unstable();
            let (members, indexes) = rules.into_iter().unzip();
            sets.entry(members)
                .or_default()
                .push((prefix.to_string(), indexes));
        }
        // Release the full workspace paths before the regex compiler allocates its tables.
        let compiled = cache.globs;
        drop(cache.ids);
        drop(globs);
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        let compile = |(members, prefixes): (Vec<usize>, Vec<(String, Vec<usize>)>)| {
            let numbered: Vec<_> = members
                .into_iter()
                .map(|id| compiled[id].clone())
                .enumerate()
                .collect();
            let mut chunks = Vec::new();
            tracing::dispatcher::with_default(&dispatch, || {
                build_glob_chunks(&numbered, rule_kind, &mut chunks);
            });
            let chunks: Arc<[GlobChunk]> = chunks.into();
            prefixes
                .into_iter()
                .filter_map(move |(prefix, rule_indexes)| {
                    (!chunks.is_empty()).then(|| {
                        (
                            prefix,
                            PrefixGroup {
                                chunks: Arc::clone(&chunks),
                                rule_indexes,
                            },
                        )
                    })
                })
        };
        // A plugin can build an index while a pool worker waits for its thread.
        let groups = if fallow_extract::holds_pool_worker() {
            sets.into_iter().flat_map(compile).collect()
        } else {
            sets.into_par_iter().flat_map_iter(compile).collect()
        };
        Self { groups }
    }

    /// The literal directory prefix of `glob` and the glob of the rest of the
    /// text. When the rest does not parse, the whole glob gets the root
    /// group. `None` when the glob does not parse at all.
    ///
    /// A rest that ends in `/` also keeps the whole glob: `globset` reads a
    /// leading `**/` without its final separator, so the rest `**/` matches
    /// `x.ts`, but `packages/a/**/` does not match `packages/a/x.ts`.
    fn split_prefix<'a>(
        glob: &'a IndexGlob,
        rule_kind: &str,
        cache: &mut GlobCache<'a>,
    ) -> Option<(&'a str, usize)> {
        let prefix = literal_dir_prefix(&glob.text);
        let rest = glob.text.get(prefix.len() + 1..).unwrap_or_default();
        if !prefix.is_empty()
            && !rest.ends_with('/')
            && let Ok(rest) = cache.intern(rest, glob.empty_alternates)
        {
            return Some((prefix, rest));
        }
        match cache.intern(&glob.text, glob.empty_alternates) {
            Ok(whole) => Some(("", whole)),
            Err(err) => {
                tracing::warn!("{rule_kind} '{}' could not be compiled: {err}", glob.text);
                None
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Positions of the globs that match `rel`, in rule order.
    ///
    /// On Windows, `rel` can contain `\` separators. `globset` matches them as
    /// `/`, so the ancestor prefixes must also be found at `\`.
    pub fn matches(&self, rel: &str) -> Vec<usize> {
        let normalized;
        let rel = if rel.contains(|c: char| c != '/' && std::path::is_separator(c)) {
            normalized = rel.replace(std::path::is_separator, "/");
            normalized.as_str()
        } else {
            rel
        };
        let mut hits = Vec::new();
        let mut collect = |prefix: &str, rest: &str| {
            if let Some(group) = self.groups.get(prefix) {
                for chunk in group.chunks.iter() {
                    #[cfg(test)]
                    GLOB_EVALS.with(|evals| evals.set(evals.get() + chunk.members.len()));
                    for hit in chunk.set.matches(rest) {
                        hits.push(group.rule_indexes[chunk.members[hit]]);
                    }
                }
            }
        };
        collect("", rel);
        // A path that starts with `/` has the root group as its first
        // ancestor too, and that group is already done.
        for (pos, byte) in rel.bytes().enumerate().skip(1) {
            if byte == b'/' {
                collect(&rel[..pos], &rel[pos + 1..]);
            }
        }
        hits.sort_unstable();
        hits
    }
}

/// Compile `members` into one glob set, or split them in halves until each
/// part compiles. A glob that does not compile alone is dropped with a warning.
fn build_glob_chunks(
    members: &[(usize, globset::Glob)],
    rule_kind: &str,
    chunks: &mut Vec<GlobChunk>,
) {
    if members.is_empty() {
        return;
    }
    let mut builder = globset::GlobSetBuilder::new();
    for (_, glob) in members {
        builder.add(glob.clone());
    }
    match builder.build() {
        Ok(set) => chunks.push(GlobChunk {
            set,
            members: members.iter().map(|(idx, _)| *idx).collect(),
        }),
        Err(err) if members.len() == 1 => {
            tracing::warn!(
                "{rule_kind} '{}' could not be compiled: {err}",
                members[0].1.glob()
            );
        }
        Err(_) => {
            let (left, right) = members.split_at(members.len() / 2);
            build_glob_chunks(left, rule_kind, chunks);
            build_glob_chunks(right, rule_kind, chunks);
        }
    }
}

/// The leading directories of `pattern` that contain no glob syntax, such as
/// `packages/app` for `packages/app/src/**/*.ts`. A file can match the pattern
/// only when this prefix is one of its ancestor directories.
fn literal_dir_prefix(pattern: &str) -> &str {
    const GLOB_META: &[char] = &['*', '?', '[', ']', '{', '}', '\\'];
    let mut start = 0;
    let mut end = 0;
    for (pos, _) in pattern.match_indices('/') {
        let segment = &pattern[start..pos];
        if segment.is_empty() || segment == "." || segment == ".." || segment.contains(GLOB_META) {
            break;
        }
        end = pos;
        start = pos + 1;
    }
    &pattern[..end]
}

#[cfg(test)]
pub mod tests {
    use super::{IndexGlob, PrefixGlobIndex, literal_dir_prefix};

    /// Enough workspace packages to make one glob set for all of them exceed
    /// the NFA size limit of `globset`.
    pub const MANY_WORKSPACES: u32 = 200;

    /// The entry globs that the Astro, Vite, Vitest, ESLint, Prettier and
    /// Tailwind plugins give for one workspace package.
    pub const WORKSPACE_PATTERNS: &[&str] = &[
        "src/pages/**/*.{astro,ts,tsx,js,jsx,mts,mjs,cts,cjs,md,mdx}",
        "src/layouts/**/*.astro",
        "src/content/**/*.{ts,js,mts,mjs,cts,cjs,md,mdx}",
        "src/middleware.{js,ts,mjs,mts,cjs,cts}",
        "src/middleware/index.{js,ts,mjs,mts,cjs,cts}",
        "src/actions/index.{js,ts,mjs,mts,cjs,cts}",
        "src/main.{ts,tsx,js,jsx}",
        "src/index.{ts,tsx,js,jsx}",
        "index.html",
        "**/*.{test,spec}.{js,jsx,ts,tsx,mjs,cjs,mts,cts}",
        "**/__tests__/**/*.{js,jsx,ts,tsx,mjs,cjs,mts,cts}",
        "**/*.{bench,benchmark}.{js,jsx,ts,tsx,mjs,cjs,mts,cts}",
        "astro.config.{ts,js,mjs}",
        "src/content/config.{js,ts,mjs,mts,cjs,cts}",
        "src/content.config.{js,ts,mjs,mts,cjs,cts}",
        "vite.config.{ts,js,mts,mjs}",
        "vite.config.*.{ts,js,mts,mjs}",
        "vitest.config.{ts,js,mts,mjs,cts,cjs}",
        "vitest.setup.{ts,js}",
        "vitest.workspace.{ts,js}",
        "**/src/setupTests.{ts,tsx,js,jsx}",
        "**/src/test-setup.{ts,tsx,js,jsx}",
        "eslint.config.{js,mjs,cjs,ts,mts,cts}",
        ".eslintrc.{js,cjs,mjs,json,yaml,yml}",
        ".prettierrc.{js,cjs,mjs,json,yaml,yml}",
        "prettier.config.{js,mjs,cjs,ts}",
        ".lintstagedrc.{js,cjs,mjs,json}",
        "lint-staged.config.{js,mjs,cjs}",
        "tailwind.config.{ts,js,cjs,mjs}",
        "**/__fixtures__/**/*.{ts,tsx,js,jsx,json}",
        "**/fixtures/**/*.{ts,tsx,js,jsx,json}",
    ];

    fn entry_glob(pattern: &str) -> IndexGlob {
        IndexGlob {
            text: pattern.to_string(),
            empty_alternates: true,
        }
    }

    /// Workspaces with the same plugin globs below their directory share one
    /// compiled glob set, and each workspace still matches only its own files.
    #[test]
    fn workspaces_with_the_same_globs_share_one_glob_set() {
        let globs: Vec<IndexGlob> = ["packages/a", "packages/b"]
            .iter()
            .flat_map(|ws| {
                ["src/**/*.test.ts", "vite.config.ts"]
                    .iter()
                    .map(move |pattern| entry_glob(&format!("{ws}/{pattern}")))
            })
            .collect();

        let index = PrefixGlobIndex::build(globs, "test pattern");

        assert!(std::sync::Arc::ptr_eq(
            &index.groups["packages/a"].chunks,
            &index.groups["packages/b"].chunks
        ));
        assert!(std::sync::Arc::ptr_eq(
            &index.groups["packages/a/src"].chunks,
            &index.groups["packages/b/src"].chunks
        ));
        assert_eq!(index.matches("packages/a/vite.config.ts"), vec![1]);
        assert_eq!(index.matches("packages/b/vite.config.ts"), vec![3]);
        assert_eq!(index.matches("packages/b/src/x/y.test.ts"), vec![2]);
        assert!(index.matches("packages/c/vite.config.ts").is_empty());
        assert!(index.matches("vite.config.ts").is_empty());
    }

    /// Issue #5196: many workspaces with the same plugin rules must share one
    /// compiled glob set per suffix shape instead of compiling one per package.
    #[test]
    fn workspace_glob_sets_stay_shared_at_scale() {
        let workspace_count = 80_usize;
        let globs: Vec<IndexGlob> = (0..workspace_count)
            .flat_map(|ws| {
                [
                    "app/**/page.tsx",
                    "app/**/layout.tsx",
                    "pages/**/*.{ts,tsx}",
                ]
                .iter()
                .map(move |pattern| entry_glob(&format!("packages/pkg{ws:03}/{pattern}")))
            })
            .collect();

        let index = PrefixGlobIndex::build(globs, "test pattern");
        let distinct_sets: rustc_hash::FxHashSet<*const [super::GlobChunk]> = index
            .groups
            .values()
            .map(|group| std::sync::Arc::as_ptr(&group.chunks))
            .collect();

        assert_eq!(
            index.groups.len(),
            workspace_count * 2,
            "each workspace creates one app group and one pages group"
        );
        assert_eq!(
            distinct_sets.len(),
            2,
            "all workspaces must share the two compiled glob sets instead of compiling one per workspace"
        );
    }

    #[test]
    fn reordered_rules_share_a_set_and_keep_their_own_match_order() {
        let index = PrefixGlobIndex::build(
            vec![
                entry_glob("a/*.{,m}js"),
                entry_glob("a/*"),
                entry_glob("b/*"),
                entry_glob("b/*.{,m}js"),
                entry_glob("c/*"),
                IndexGlob {
                    text: "c/*.{,m}js".into(),
                    empty_alternates: false,
                },
            ],
            "test pattern",
        );
        assert!(std::sync::Arc::ptr_eq(
            &index.groups["a"].chunks,
            &index.groups["b"].chunks
        ));
        assert_eq!(index.matches("a/file.js"), [0, 1]);
        assert_eq!(index.matches("b/file.js"), [2, 3]);
        assert_eq!(index.matches("c/file.js"), [4]);
        assert_eq!(index.matches("c/file.mjs"), [4, 5]);
    }

    #[test]
    fn glob_index_splits_a_prefix_group_that_is_too_large() {
        let globs: Vec<IndexGlob> = (0..MANY_WORKSPACES)
            .flat_map(|ws| {
                WORKSPACE_PATTERNS
                    .iter()
                    .map(move |pattern| entry_glob(&format!("{{packages,apps}}/p{ws}/{pattern}")))
            })
            .collect();

        let index = PrefixGlobIndex::build(globs, "test pattern");

        assert!(index.groups[""].chunks.len() > 1, "the group is split");
        for ws in 0..MANY_WORKSPACES {
            let path = format!("packages/p{ws}/src/a.test.ts");
            assert!(!index.matches(&path).is_empty(), "no match for {path}");
        }
    }

    #[test]
    fn literal_dir_prefix_stops_at_glob_syntax() {
        assert_eq!(
            literal_dir_prefix("packages/app/src/**/*.ts"),
            "packages/app/src"
        );
        assert_eq!(
            literal_dir_prefix("packages/app/index.html"),
            "packages/app"
        );
        assert_eq!(literal_dir_prefix("packages/{a,b}/index.ts"), "packages");
        assert_eq!(literal_dir_prefix("**/*.test.ts"), "");
        assert_eq!(literal_dir_prefix("index.ts"), "");
        assert_eq!(literal_dir_prefix("./src/index.ts"), "");
        assert_eq!(literal_dir_prefix("/abs/index.ts"), "");
        assert_eq!(literal_dir_prefix("src/\\*.ts"), "src");
    }

    #[test]
    fn glob_index_matches_like_one_glob_set() {
        let mut patterns: Vec<String> = vec![
            "**/*.test.ts".to_string(),
            "src/index.ts".to_string(),
            "{packages,apps}/*/src/main.ts".to_string(),
            "packages/*/vite.config.ts".to_string(),
            "apps/b/**".to_string(),
            "packages/a/*.ts".to_string(),
            "packages/a/{,x}y.ts".to_string(),
            "packages/a/".to_string(),
            "packages/a/**/".to_string(),
            "packages/a/**/x/".to_string(),
        ];
        for ws in ["packages/a", "packages/a/nested", "apps/b"] {
            patterns.extend(WORKSPACE_PATTERNS.iter().map(|p| format!("{ws}/{p}")));
        }
        let paths = [
            "src/index.ts",
            "src/a.test.ts",
            "packages/a/src/a.test.ts",
            "packages/a/src/main.ts",
            "packages/a/vite.config.ts",
            "packages/a/index.html",
            "packages/a/nested/src/pages/x.astro",
            "packages/a/nested/eslint.config.js",
            "packages/ab/src/index.ts",
            "apps/b/src/pages/index.astro",
            "apps/b/src/main.ts",
            "apps/b/fixtures/data.json",
            "apps/c/src/index.ts",
            "packages/a/x.ts",
            "packages/a/y.ts",
            "packages/a/xy.ts",
            "packages/a/deep/x.ts",
            "packages/a/x/y",
            "packages/a/c/../d",
        ];
        let mut builder = globset::GlobSetBuilder::new();
        for pattern in &patterns {
            builder.add(crate::plugins::entry_rule_glob(pattern).expect("valid glob"));
        }
        let single = builder.build().expect("small set builds");
        let index = PrefixGlobIndex::build(
            patterns.iter().map(|p| entry_glob(p)).collect(),
            "test pattern",
        );

        for path in paths {
            let mut expected = single.matches(path);
            expected.sort_unstable();
            assert_eq!(index.matches(path), expected, "matches for {path}");
            // On Windows, the walker gives relative paths with `\` separators.
            let native = path.replace('/', std::path::MAIN_SEPARATOR_STR);
            let mut expected = single.matches(&native);
            expected.sort_unstable();
            assert_eq!(index.matches(&native), expected, "matches for {native}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn glob_index_matches_backslash_paths() {
        let index = PrefixGlobIndex::build(
            ["packages/app/**/*.test.ts", "src/main.{ts,tsx}"]
                .iter()
                .map(|p| entry_glob(p))
                .collect(),
            "test pattern",
        );

        assert_eq!(index.matches(r"packages\app\src\a.test.ts"), vec![0]);
        assert_eq!(index.matches(r"src\main.tsx"), vec![1]);
    }
}
