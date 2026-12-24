use super::*;

/// Source-file extensions scanned for Tailwind utility-class-shaped tokens when
/// crediting `@theme` token usage. Mirrors the font-family source scan (markup,
/// JS/TS className strings / `clsx` args / CSS-in-JS, preprocessor stylesheets)
/// but deliberately EXCLUDES plain `.css`, which would re-read the `@theme`
/// DEFINITION and self-credit every token.
const THEME_USAGE_SOURCE_EXTS: &[&str] = &[
    "scss", "sass", "less", "js", "jsx", "ts", "tsx", "mjs", "cjs", "vue", "svelte", "astro",
    "html", "mdx",
];

/// Visit every Tailwind-utility-shaped token in `source` as `(token, line)`.
///
/// The scan visits each byte once and counts newlines when `track_lines` is
/// true, so cost stays linear in source length. Returning `false` from `visit`
/// stops the scan early.
fn for_each_class_shaped_token<'a, F>(source: &'a str, track_lines: bool, mut visit: F)
where
    F: FnMut(&'a str, u32) -> bool,
{
    let bytes = source.as_bytes();
    let mut line = 1u32;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_lowercase() || bytes[i].is_ascii_digit() || bytes[i] == b'-')
            {
                i += 1;
            }
            let tok = source[start..i].trim_matches('-');
            if tok.contains('-')
                && tok.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && !visit(tok, line)
            {
                return;
            }
        } else {
            if track_lines {
                #[cfg(test)]
                tests::note_line_byte();
                if b == b'\n' {
                    line = line.saturating_add(1);
                }
            }
            i += 1;
        }
    }
}

/// Collect every Tailwind-utility-shaped token from `source` into `out`: a
/// maximal run of `[a-z0-9-]` that, with leading/trailing `-` trimmed, still
/// contains a `-` and starts with a lowercase letter. Captures `bg-brand`,
/// `rounded-card`, `text-2xl`, and the `color-brand` core of a
/// `var(--color-brand)` / `[--color-brand]` reference. Deliberately captures the
/// dashed SHAPE, never a bare word, so a dictionary-word theme name
/// (`brand`/`card`/`muted`) is credited only by a real `-<name>` utility suffix,
/// not by the word appearing anywhere in source.
fn collect_class_shaped_tokens(source: &str, out: &mut rustc_hash::FxHashSet<String>) {
    for_each_class_shaped_token(source, false, |tok, _| {
        if !out.contains(tok) {
            out.insert(tok.to_owned());
        }
        true
    });
}

/// Location-aware sibling of [`collect_class_shaped_tokens`]: appends every
/// Tailwind-utility-shaped token in `source` to `out` as `(token, rel, line)`.
#[cfg(test)]
fn collect_class_shaped_tokens_located(
    source: &str,
    rel: &str,
    out: &mut Vec<(String, std::sync::Arc<str>, u32)>,
) {
    let rel: std::sync::Arc<str> = std::sync::Arc::from(rel);
    for_each_class_shaped_token(source, true, |tok, line| {
        out.push((tok.to_owned(), std::sync::Arc::clone(&rel), line));
        true
    });
}

/// Tailwind v4 `@theme` design tokens (`--color-brand`, `--radius-card`) defined
/// in a stylesheet but used by no generated utility, `var()` read, `@apply`, or
/// arbitrary value anywhere in the project: dead design tokens (the
/// `unused-export` of the token era). Heavily gated to stay near-zero-false-
/// positive (panel BLOCKs):
///
/// - **Partial scope** (`changed_files` / `ws_roots`): abstain. A partial view
///   cannot prove a token dead.
/// - **v4 gate**: emit only when the project declares a `tailwindcss` dependency
///   AND at least one `@theme` token was found.
/// - **Tailwind plugin** (`@plugin` / config `plugins[]`): abstain. A plugin can
///   consume tokens invisibly to the scan (the DI blind spot). The same applies
///   to an `@config` file that is not a literal object.
/// - **Published library**: a token defined in a stylesheet that is a published
///   package surface is a public design-token API consumed downstream; skip it.
/// - **Variant namespaces** (`--breakpoint-*` / `--container-*`): excluded from
///   candidacy in this version. Crediting their `<name>:` / `@<name>:` variant
///   usage robustly needs a dedicated variant parser; a follow-up can add it.
///   (Acceptance criterion 7: excluded when the variant scan is not built.)
///
/// The usage test is false-negative-leaning by design: every check CREDITS usage,
/// so a genuinely-dead token is missed before a live one is flagged.
pub(super) struct UnusedThemeTokenScanInput<'a> {
    pub(super) tokens: &'a CssTokenSets,
    pub(super) config: &'a ResolvedConfig,
    pub(super) changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) output_changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    pub(super) summary: &'a mut fallow_output::CssAnalyticsSummary,
}

/// A classified `@theme` token candidate (namespace + name + definition site)
/// surviving the variant / published-library / unknown-namespace filters.
#[derive(Clone)]
pub(super) struct ThemeTokenCandidate {
    pub(super) token: String,
    pub(super) namespace: String,
    pub(super) name: String,
    pub(super) value: String,
    pub(super) path: String,
    pub(super) line: u32,
}

pub(super) fn classify_theme_token_candidates_from_tokens(
    tokens: &CssTokenSets,
    config: &ResolvedConfig,
) -> Vec<ThemeTokenCandidate> {
    let published = published_css_paths(config);
    classify_theme_token_candidates_with_published(tokens, &published)
}

fn classify_theme_token_candidates_with_published(
    tokens: &CssTokenSets,
    published: &rustc_hash::FxHashSet<String>,
) -> Vec<ThemeTokenCandidate> {
    let mut candidates: Vec<ThemeTokenCandidate> = Vec::new();
    for (raw, definition) in &tokens.theme_token_definers {
        if published.contains(&definition.path) {
            continue;
        }
        let Some(classified) = tailwind_theme::classify(raw) else {
            continue;
        };
        if classified.is_variant {
            continue;
        }
        candidates.push(ThemeTokenCandidate {
            token: format!("--{raw}"),
            namespace: classified.namespace,
            name: classified.name,
            value: definition.value.clone(),
            path: definition.path.clone(),
            line: definition.line,
        });
    }
    candidates
}

/// The `var()` read surface: CSS-side `@theme` reads plus referenced custom
/// properties (leading dashes trimmed to the property key form).
fn collect_theme_var_reads(tokens: &CssTokenSets) -> rustc_hash::FxHashSet<String> {
    let mut var_reads: rustc_hash::FxHashSet<String> = tokens.theme_var_reads.clone();
    for referenced in &tokens.referenced_custom_props {
        var_reads.insert(referenced.trim_start_matches('-').to_owned());
    }
    var_reads
}

/// Shared scan plan for unused `@theme` tokens and located `@theme` token
/// consumers, executed inside the single fused source scan pass.
pub(super) struct ThemeUsageScanPlan {
    unused_candidates: Vec<(ThemeTokenCandidate, String)>,
    unused_found: Vec<std::sync::atomic::AtomicBool>,
    unused_found_count: std::sync::atomic::AtomicUsize,
    consumer_candidates: Vec<ThemeTokenCandidate>,
    consumer_dash_names: Vec<String>,
}

impl ThemeUsageScanPlan {
    pub(super) fn new(
        tokens: &CssTokenSets,
        config: &ResolvedConfig,
        published: &rustc_hash::FxHashSet<String>,
        output_changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
    ) -> Self {
        let all_candidates = classify_theme_token_candidates_with_published(tokens, published);
        let var_reads = collect_theme_var_reads(tokens);
        let mut apply_tokens = rustc_hash::FxHashSet::default();
        for apply in &tokens.apply_tokens {
            collect_class_shaped_tokens(apply, &mut apply_tokens);
        }

        let mut unused_candidates = Vec::new();
        let mut consumer_candidates = Vec::new();
        let mut seen_consumer_suffixes = rustc_hash::FxHashSet::default();
        let mut consumer_dash_names = Vec::new();

        for candidate in all_candidates {
            let dash_name = format!("-{}", candidate.name);
            let raw = candidate.token.trim_start_matches('-');
            let already_used = var_reads.contains(raw)
                || apply_tokens
                    .iter()
                    .any(|t| t.len() > dash_name.len() && t.ends_with(dash_name.as_str()));
            let in_consumer_scope = output_changed_files.is_none_or(|changed| {
                css_output_path_in_changed_scope(&candidate.path, config, changed)
            });
            if in_consumer_scope {
                if seen_consumer_suffixes.insert(dash_name.clone()) {
                    consumer_dash_names.push(dash_name.clone());
                }
                if !already_used {
                    unused_candidates.push((candidate.clone(), dash_name));
                }
                consumer_candidates.push(candidate);
            } else if !already_used {
                unused_candidates.push((candidate, dash_name));
            }
        }

        let unused_found = std::iter::repeat_with(|| std::sync::atomic::AtomicBool::new(false))
            .take(unused_candidates.len())
            .collect();
        Self {
            unused_candidates,
            unused_found,
            unused_found_count: std::sync::atomic::AtomicUsize::new(0),
            consumer_candidates,
            consumer_dash_names,
        }
    }

    fn needs_unused_scan(&self) -> bool {
        self.unused_found_count
            .load(std::sync::atomic::Ordering::Relaxed)
            < self.unused_candidates.len()
    }

    pub(super) const fn needs_consumer_scan(&self) -> bool {
        !self.consumer_dash_names.is_empty()
    }

    pub(super) fn needs_source_scan(&self) -> bool {
        self.needs_unused_scan() || self.needs_consumer_scan()
    }

    pub(super) fn snapshot_unused_found(&self) -> Vec<bool> {
        self.unused_found
            .iter()
            .map(|flag| flag.load(std::sync::atomic::Ordering::Relaxed))
            .collect()
    }

    pub(super) fn apply_pre_found_unused(&self, pre: &[bool]) {
        for (idx, &found) in pre.iter().enumerate() {
            if found
                && let Some(flag) = self.unused_found.get(idx)
                && !flag.swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                self.unused_found_count
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    pub(super) fn clear_consumer_scan(&mut self) {
        self.consumer_candidates.clear();
        self.consumer_dash_names.clear();
    }

    pub(super) fn is_target_extension(extension: Option<&str>) -> bool {
        extension.is_some_and(|ext| THEME_USAGE_SOURCE_EXTS.contains(&ext))
    }

    fn mark_unused_token(&self, tok: &str) {
        for (idx, (_, dash_name)) in self.unused_candidates.iter().enumerate() {
            if !self.unused_found[idx].load(std::sync::atomic::Ordering::Relaxed)
                && tok.len() > dash_name.len()
                && tok.ends_with(dash_name.as_str())
                && !self.unused_found[idx].swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                self.unused_found_count
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    pub(super) fn scan_source(
        &self,
        source: &str,
        rel: &str,
        located_out: &mut Vec<(String, std::sync::Arc<str>, u32)>,
    ) {
        let mut seen_for_unused: rustc_hash::FxHashSet<&str> = rustc_hash::FxHashSet::default();
        if self.needs_consumer_scan() {
            let rel: std::sync::Arc<str> = std::sync::Arc::from(rel);
            for_each_class_shaped_token(source, true, |tok, line| {
                if self.needs_unused_scan() && seen_for_unused.insert(tok) {
                    self.mark_unused_token(tok);
                }
                if self
                    .consumer_dash_names
                    .iter()
                    .any(|s| tok.len() > s.len() && tok.ends_with(s.as_str()))
                {
                    located_out.push((tok.to_owned(), std::sync::Arc::clone(&rel), line));
                }
                true
            });
        } else if self.needs_unused_scan() {
            for_each_class_shaped_token(source, false, |tok, _| {
                if seen_for_unused.insert(tok) {
                    self.mark_unused_token(tok);
                }
                self.needs_unused_scan()
            });
        }
    }

    pub(super) fn finish(
        self,
        tokens: &CssTokenSets,
        utility_located: &[(String, std::sync::Arc<str>, u32)],
        summary: &mut fallow_output::CssAnalyticsSummary,
    ) -> (
        Vec<fallow_output::UnusedThemeToken>,
        Vec<fallow_output::TokenConsumers>,
    ) {
        use fallow_output::{CssCandidateAction, UnusedThemeToken};

        let mut unused: Vec<UnusedThemeToken> = self
            .unused_candidates
            .into_iter()
            .enumerate()
            .filter_map(|(idx, (candidate, _))| {
                (!self.unused_found[idx].load(std::sync::atomic::Ordering::Relaxed)).then(|| {
                    UnusedThemeToken {
                        actions: vec![CssCandidateAction::verify_unused_theme_token(
                            &candidate.token,
                            &candidate.namespace,
                            &candidate.name,
                        )],
                        token: candidate.token,
                        namespace: candidate.namespace,
                        path: candidate.path,
                        line: candidate.line,
                    }
                })
            })
            .collect();
        unused.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.token.cmp(&b.token))
        });
        summary.unused_theme_tokens = saturate_len(unused.len());

        let consumers =
            build_token_consumers_from_located(tokens, self.consumer_candidates, utility_located);
        (unused, consumers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Bytes that the line count of the class token scan read on this
        /// thread, so a test can pin a linear cost.
        static LINE_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn note_line_byte() {
        LINE_BYTES.with(|read| read.set(read.get() + 1));
    }

    fn line_bytes_for(source: &str) -> (usize, usize) {
        LINE_BYTES.with(|read| read.set(0));
        let mut out = Vec::new();
        collect_class_shaped_tokens_located(source, "src/a.html", &mut out);
        (out.len(), LINE_BYTES.with(std::cell::Cell::get))
    }

    #[test]
    fn located_class_token_lines_read_each_byte_once() {
        use std::fmt::Write as _;
        let mut read = Vec::new();
        for count in [2000, 4000] {
            let mut source = String::from("<div>\n");
            for i in 0..count {
                let _ = write!(source, " text-{i}");
            }
            source.push_str("\n</div>\n");
            let (tokens, bytes) = line_bytes_for(&source);
            assert_eq!(tokens, count);
            // The line count reads each byte between tokens once. A prefix
            // rescan for each token reads about count * len / 2 bytes.
            let between_tokens = source
                .bytes()
                .filter(|b| !(b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-'))
                .count();
            assert_eq!(bytes, between_tokens, "of {} bytes", source.len());
            read.push(bytes);
        }
        // Twice the tokens on the same line read about twice the bytes.
        assert!(read[1] <= 2 * read[0] + 16, "read {read:?}");
    }

    #[test]
    fn located_class_tokens_match_a_prefix_rescan() {
        use std::fmt::Write as _;
        let mut source = String::from("<div class=\"bg-brand\">\r\n");
        for i in 0..200 {
            let _ = write!(source, " text-{i} p-x");
        }
        source.push_str("\n\n-rounded-card- word\nlast-one é mt-2\n");

        let mut got = Vec::new();
        collect_class_shaped_tokens_located(&source, "src/a.html", &mut got);

        let mut want = Vec::new();
        let bytes = source.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_lowercase() || bytes[i].is_ascii_digit() || bytes[i] == b'-')
            {
                i += 1;
            }
            if i == start {
                i += 1;
                continue;
            }
            let tok = source[start..i].trim_matches('-');
            if tok.contains('-') && tok.as_bytes().first().is_some_and(u8::is_ascii_lowercase) {
                let line = 1 + source[..start].bytes().filter(|&b| b == b'\n').count();
                want.push((tok.to_owned(), u32::try_from(line).unwrap_or(u32::MAX)));
            }
        }

        let got_pairs: Vec<(String, u32)> = got
            .iter()
            .map(|(tok, _, line)| (tok.clone(), *line))
            .collect();
        assert_eq!(got_pairs, want);
        assert!(got.iter().all(|(_, rel, _)| &**rel == "src/a.html"));
        assert_eq!(got_pairs.first(), Some(&("bg-brand".to_owned(), 1)));
        assert_eq!(got_pairs.last(), Some(&("mt-2".to_owned(), 5)));
    }

    #[test]
    fn theme_usage_scan_plan_tracks_unused_tokens_and_scopes_consumers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            2,
            true,
            true,
            None,
        );
        let mut tokens = CssTokenSets::default();
        tokens.theme_token_definers.insert(
            "color-used".to_owned(),
            ThemeTokenDefinition {
                path: "src/theme.css".to_owned(),
                line: 2,
                value: "#111111".to_owned(),
            },
        );
        tokens.theme_token_definers.insert(
            "color-dead".to_owned(),
            ThemeTokenDefinition {
                path: "src/theme.css".to_owned(),
                line: 3,
                value: "#222222".to_owned(),
            },
        );
        let published = rustc_hash::FxHashSet::default();

        // When the theme file is out of output scope, consumer scanning is skipped
        // while unused-token detection still scans source and credits `--color-used`.
        let mut changed = rustc_hash::FxHashSet::default();
        changed.insert(root.join("src/App.tsx"));
        let plan = ThemeUsageScanPlan::new(&tokens, &config, &published, Some(&changed));
        assert!(!plan.needs_consumer_scan());
        assert!(plan.needs_unused_scan());
        let mut located = Vec::new();
        plan.scan_source("<div className=\"bg-used\" />", "src/App.tsx", &mut located);
        assert!(located.is_empty());
        let mut summary = fallow_output::CssAnalyticsSummary::default();
        let (unused, consumers) = plan.finish(&tokens, &located, &mut summary);
        assert_eq!(unused.len(), 1);
        assert_eq!(unused[0].token, "--color-dead");
        assert_eq!(summary.unused_theme_tokens, 1);
        assert!(consumers.is_empty());

        // When the theme file is in output scope, matching consumer uses are collected.
        changed.insert(root.join("src/theme.css"));
        let plan = ThemeUsageScanPlan::new(&tokens, &config, &published, Some(&changed));
        assert!(plan.needs_consumer_scan());
        let mut located = Vec::new();
        plan.scan_source(
            "export const A = () => <div className=\"bg-used text-unrelated\" />;",
            "src/App.tsx",
            &mut located,
        );
        assert_eq!(located.len(), 1);
        assert_eq!(located[0].0, "bg-used");
        let mut summary = fallow_output::CssAnalyticsSummary::default();
        let (unused, consumers) = plan.finish(&tokens, &located, &mut summary);
        assert_eq!(unused.len(), 1);
        assert_eq!(consumers.len(), 2);
        let used_consumer = consumers
            .iter()
            .find(|c| c.token == "--color-used")
            .unwrap();
        assert_eq!(used_consumer.consumer_count, 1);
        assert_eq!(used_consumer.consumers[0].path, "src/App.tsx");
    }
}
