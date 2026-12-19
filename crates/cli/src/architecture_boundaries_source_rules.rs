//! The source rules in the root `Cargo.toml` compare whole tokens, and a rule
//! with `scope = "production"` skips a file that it cannot parse. These tests
//! read the patterns of the rules and cover both gaps.

use std::collections::BTreeSet;

use rustc_hash::FxHashMap;
use serde::Deserialize;

use super::{read_manifest, read_source_without_line_comments, rust_sources_under, workspace_root};

/// The rules that also deny each longer name with the pattern in it, for
/// example `find_duplication_cached` for `find_duplication`.
const LONGER_NAME_RULES: &[&str] = &[
    "no-compile-time-manifest-dir",
    "no-process-env-mutation",
    "core-backend-stays-an-adapter",
    "engine-owners-bypass-core-backend",
    "trace-does-not-use-core-backend",
    "analysis-starts-in-a-session",
    "engine-root-surface",
    "core-root-surface",
    "core-messages-name-no-private-record",
    "output-contracts-from-types",
    "no-removed-engine-root-exports",
    "workspace-discovery-through-engine",
    "lsp-editor-contracts-from-types",
    "programmatic-owns-health-contracts",
    "health-option-derivation-stays-internal",
    "engine-wraps-extract-and-graph-types",
    "graph-facts-from-engine",
    "audit-styling-from-output",
    "surfaces-share-the-session",
    "list-inventory-owned-by-engine",
    "workspaces-from-the-session",
    "public-api-keys-from-engine",
    "one-duplication-run-per-project",
    "standalone-health-parses-uncached",
    "rule-text-from-registry",
    "no-legacy-root-envelope",
    "workspace-scope-owned-by-engine",
    "base-worktree-cache-from-repo-refs",
    "git-facts-owned-by-repo-refs",
    "audit-runtime-git-facts-from-repo-refs",
    "git-probe-arguments-owned-by-repo-refs",
    "mcp-tools-read-the-ambient-scope",
    "one-plugin-diagnostics-writer",
    "one-source-discovery-diagnostics-writer",
    "analysis-diagnostics-from-the-dead-code-pass",
    "diagnostics-fold-owned-by-the-session",
];

/// The words that need the raw form when they name an item.
const KEYWORDS: &str = "abstract as async await become box break const continue do dyn else enum \
    extern false final fn for gen if impl in let loop macro match mod move mut override priv pub \
    ref return static struct trait true try type typeof unsafe unsized use virtual where while \
    yield";

#[derive(Deserialize)]
struct SourceRule {
    rule: String,
    paths: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    deny: Vec<String>,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    allow: Vec<AllowedFile>,
}

#[derive(Deserialize)]
struct AllowedFile {
    path: String,
    max: usize,
    #[serde(default)]
    require: Vec<String>,
}

impl SourceRule {
    fn files(&self) -> BTreeSet<String> {
        let excluded = |file: &str| {
            let mut paths = self.exclude.iter();
            paths.any(|path| file == path || file.starts_with(&format!("{path}/")))
        };
        let mut files = BTreeSet::new();
        for path in &self.paths {
            if workspace_root().join(path).is_file() {
                files.insert(path.clone());
            } else {
                files.extend(rust_sources_under([path.as_str()]));
            }
        }
        files.retain(|file| !excluded(file));
        files
    }

    fn max(&self, file: &str) -> usize {
        let mut allowed = self.allow.iter();
        allowed
            .find(|entry| entry.path == file)
            .map_or(0, |entry| entry.max)
    }
}

fn source_rules() -> Vec<SourceRule> {
    let manifest = read_manifest("Cargo.toml");
    manifest["workspace"]["metadata"]["fallow"]["boundaries"]["sources"]
        .clone()
        .try_into()
        .expect("read the source rules")
}

fn read_code(path: &str) -> String {
    read_source_without_line_comments(path).unwrap_or_else(|error| panic!("read {path}: {error}"))
}

fn without_whitespace(text: &str) -> String {
    text.split_whitespace().collect()
}

#[test]
fn denied_names_stay_out_in_each_longer_form() {
    let rules = source_rules();
    let mut sources: FxHashMap<String, (String, String)> = FxHashMap::default();
    let mut failures = Vec::new();
    for name in LONGER_NAME_RULES {
        let rule = rules
            .iter()
            .find(|rule| rule.rule == *name)
            .unwrap_or_else(|| panic!("the root Cargo.toml has no source rule `{name}`"));
        let patterns: Vec<String> = rule
            .deny
            .iter()
            .map(|text| without_whitespace(text))
            .collect();
        for path in rule.files() {
            let (all, production) = sources.entry(path.clone()).or_insert_with(|| {
                let source = read_code(&path);
                let production = source.split("\n#[cfg(test)]").next().unwrap_or_default();
                (without_whitespace(&source), without_whitespace(production))
            });
            let code = if rule.scope == "production" {
                production
            } else {
                all
            };
            let places: BTreeSet<(usize, &str)> = patterns
                .iter()
                .flat_map(|pattern| code.match_indices(pattern.as_str()))
                .collect();
            let count = places
                .iter()
                .map(|(at, _)| at)
                .collect::<BTreeSet<_>>()
                .len();
            let max = rule.max(&path);
            if count != max {
                let found: BTreeSet<&str> = places.into_iter().map(|(_, text)| text).collect();
                failures.push(format!(
                    "{name}: {path} has {count} of {max} places: {found:?}"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "read the message of each rule in the root Cargo.toml: {failures:#?}"
    );
}

/// cargo-fallow gives only a warning for a file that does not parse as a
/// module, so a rule with `require` does not protect such a file.
#[test]
fn required_code_is_in_each_file_of_a_source_rule() {
    let mut failures = Vec::new();
    for rule in source_rules() {
        for AllowedFile { path, require, .. } in &rule.allow {
            let code = without_whitespace(&read_code(path));
            for pattern in require {
                if !code.contains(&without_whitespace(pattern)) {
                    failures.push(format!("{}: {path} must contain `{pattern}`", rule.rule));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// `r#name` is another token than `name`, so a source rule does not find it.
/// A file that `include!` reads can be an expression, which a source rule with
/// `scope = "production"` cannot parse.
#[test]
fn sources_use_no_form_that_a_source_rule_cannot_read() {
    let mut failures = Vec::new();
    for path in rust_sources_under(["crates"]) {
        let source = read_code(&path);
        for (at, _) in source.match_indices("r#") {
            let name: String = source[at + 2..]
                .chars()
                .take_while(|c| is_name_char(*c))
                .collect();
            let starts_a_token = !source[..at].ends_with(is_name_char);
            if starts_a_token && !name.is_empty() && !KEYWORDS.split(' ').any(|word| word == name) {
                failures.push(format!("{path}: write `{name}` without the raw form"));
            }
        }
        let includes_a_source = source.match_indices("include").any(|(at, word)| {
            let before = source[..at].trim_end();
            let after = source[at + word.len()..].trim_start();
            let renamed = after.starts_with("as ") && before.ends_with([':', '{', ',']);
            let called = after.strip_prefix('!').is_some_and(|rest| {
                let call: String = rest.split_whitespace().take(3).collect();
                let argument = call.trim_start_matches(['(', '[', '{']);
                !call.starts_with('=') && !argument.starts_with("concat!(env!(\"OUT_DIR\")")
            });
            renamed || called
        });
        if includes_a_source {
            failures.push(format!(
                "{path}: use a module, and the include macro only for `OUT_DIR`"
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
