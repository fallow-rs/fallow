use super::*;
use fallow_types::sort_rows;

/// Shortest authored CSS class that can be a credible typo target. Below this a
/// one-edit near miss is too likely to be a coincidental collision between two
/// short real words (`catch` vs `match`, `list` vs `last`) rather than a typo.
/// Real component-class typos are compound / hyphenated and comfortably longer.
/// (Real-world smoke on Svelte: `catch` vs `match` in test fixtures.)
const MIN_DEFINED_CLASS_LEN: usize = 6;
/// Shortest markup token worth typo-checking, for the same reason. One below the
/// defined floor, since a one-edit pair differs in length by at most one.
const MIN_TOKEN_LEN: usize = 5;

/// Find the best one-edit typo suggestion for a markup token among the defined
/// classes, using a length-bucketed index so only classes of length `len-1`,
/// `len`, `len+1` are compared. Returns the lexicographically smallest defined
/// class at edit distance one (deterministic), or `None`.
fn best_class_suggestion<'a>(
    token: &str,
    by_len: &'a rustc_hash::FxHashMap<usize, Vec<&'a str>>,
) -> Option<&'a str> {
    let len = token.len();
    let mut best: Option<&str> = None;
    for candidate_len in [len.wrapping_sub(1), len, len + 1] {
        let Some(bucket) = by_len.get(&candidate_len) else {
            continue;
        };
        for &defined in bucket {
            if defined.len() < MIN_DEFINED_CLASS_LEN {
                continue;
            }
            if fallow_extract::css_classes::is_typo_edit(token, defined)
                && best.is_none_or(|current| defined < current)
            {
                best = Some(defined);
            }
        }
    }
    best
}

/// True when a markup class token is Tailwind-flavored (a variant prefix `:`,
/// an opacity `/`, or an arbitrary-value bracket), so it is not an authored CSS
/// class and never a typo candidate.
fn is_tailwind_shaped(token: &str) -> bool {
    token.contains([':', '/', '[', ']'])
}

/// Length-bucketed index over the typo-target classes for O(1)-ish near-miss.
/// Drops names ending in `-` / `_`: those are SCSS interpolation artifacts
/// (`.display-#{$i}` parsed by lightningcss as a partial `display-`), never a
/// real typo target.
fn build_typo_target_index(
    defined: &rustc_hash::FxHashSet<String>,
) -> rustc_hash::FxHashMap<usize, Vec<&str>> {
    let mut by_len: rustc_hash::FxHashMap<usize, Vec<&str>> = rustc_hash::FxHashMap::default();
    for class in defined {
        if class.len() >= MIN_DEFINED_CLASS_LEN && !class.ends_with('-') && !class.ends_with('_') {
            by_len.entry(class.len()).or_default().push(class.as_str());
        }
    }
    by_len
}

/// The project-wide inputs of the typo check, shared by every markup file.
pub(super) struct TypoTargets<'a> {
    pub(super) defined: &'a rustc_hash::FxHashSet<String>,
    pub(super) by_len: rustc_hash::FxHashMap<usize, Vec<&'a str>>,
    /// The project loads Tailwind, so utility-shaped tokens are not checked.
    pub(super) uses_tailwind: bool,
}

pub(super) fn build_typo_targets(
    defined: &rustc_hash::FxHashSet<String>,
    uses_tailwind: bool,
) -> TypoTargets<'_> {
    TypoTargets {
        defined,
        by_len: build_typo_target_index(defined),
        uses_tailwind,
    }
}

/// Collect the likely-typo class references from already-scanned markup tokens
/// into `out`, deduping by `(rel, line, value)` via `seen`.
pub(super) fn collect_unresolved_class_refs_from_tokens(
    tokens: &[fallow_extract::css_classes::MarkupClassToken],
    rel: &str,
    targets: &TypoTargets<'_>,
    seen: &mut rustc_hash::FxHashSet<(String, u32, String)>,
    out: &mut Vec<fallow_output::UnresolvedClassReference>,
) {
    use fallow_output::{CssCandidateAction, UnresolvedClassReference};
    for token in tokens {
        if token.value.len() < MIN_TOKEN_LEN
            || is_tailwind_shaped(&token.value)
            || (targets.uses_tailwind && tailwind_utilities::is_tailwind_utility(&token.value))
            || targets.defined.contains(&token.value)
        {
            continue;
        }
        let Some(suggestion) = best_class_suggestion(&token.value, &targets.by_len) else {
            continue;
        };
        let key = (rel.to_owned(), token.line, token.value.clone());
        if !seen.insert(key) {
            continue;
        }
        out.push(UnresolvedClassReference {
            actions: vec![CssCandidateAction::verify_unresolved_class(
                &token.value,
                suggestion,
            )],
            class: token.value.clone(),
            suggestion: suggestion.to_owned(),
            path: rel.to_owned(),
            line: token.line,
        });
    }
}

pub(super) fn sort_unresolved_class_references(
    out: &mut [fallow_output::UnresolvedClassReference],
) {
    sort_rows(out, |a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.class.cmp(&b.class))
    });
}

/// Blank every `@font-face { ... }` block in a (lowercased) source so a declared
/// family's own `font-family:` inside its definition does not self-credit when
/// the source is scanned for OTHER references to that family. The `@font-face`,
/// `{`, and `}` boundaries are ASCII, so replacing the whole block range with
/// spaces preserves UTF-8 validity (any multi-byte family name inside the block
/// is fully within the replaced range).
fn mask_font_face_blocks(lower_source: &str) -> String {
    if !lower_source.contains("@font-face") {
        return lower_source.to_owned();
    }
    let mut bytes = lower_source.as_bytes().to_vec();
    let sb = lower_source.as_bytes();
    let mut search = 0;
    while let Some(rel) = lower_source[search..].find("@font-face") {
        let start = search + rel;
        let Some(brace_rel) = lower_source[start..].find('{') else {
            break;
        };
        let mut depth = 0usize;
        let mut j = start + brace_rel;
        while j < sb.len() {
            match sb[j] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        let end = (j + 1).min(bytes.len());
        for b in &mut bytes[start..end] {
            *b = b' ';
        }
        search = end;
    }
    String::from_utf8(bytes).unwrap_or_else(|_| lower_source.to_owned())
}

/// Plan for checking whether candidate unused `@font-face` families appear in
/// source files outside their own `@font-face` blocks.
///
/// The CSS-only set difference misses font families applied from JavaScript or
/// canvas code and families referenced from `.scss` or `.sass` themes that the
/// CSS parser skips.
pub(super) struct FontFaceScanPlan {
    pairs: Vec<(String, String)>,
    found_flags: Vec<std::sync::atomic::AtomicBool>,
    found_count: std::sync::atomic::AtomicUsize,
}

impl FontFaceScanPlan {
    pub(super) fn new(candidates: &[fallow_output::UnusedFontFace]) -> Self {
        let pairs: Vec<(String, String)> = candidates
            .iter()
            .map(|c| (c.family.clone(), c.family.to_ascii_lowercase()))
            .collect();
        let found_flags = std::iter::repeat_with(|| std::sync::atomic::AtomicBool::new(false))
            .take(pairs.len())
            .collect();
        Self {
            pairs,
            found_flags,
            found_count: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub(super) fn is_done(&self) -> bool {
        self.found_count.load(std::sync::atomic::Ordering::Relaxed) >= self.pairs.len()
    }

    pub(super) fn snapshot_found(&self) -> Vec<bool> {
        self.found_flags
            .iter()
            .map(|flag| flag.load(std::sync::atomic::Ordering::Relaxed))
            .collect()
    }

    pub(super) fn apply_pre_found(&self, pre: &[bool]) {
        for (idx, &found) in pre.iter().enumerate() {
            if found
                && let Some(flag) = self.found_flags.get(idx)
                && !flag.swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                self.found_count
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    pub(super) fn is_target_extension(extension: Option<&str>) -> bool {
        matches!(
            extension,
            Some(
                "css"
                    | "scss"
                    | "sass"
                    | "less"
                    | "js"
                    | "jsx"
                    | "ts"
                    | "tsx"
                    | "mjs"
                    | "cjs"
                    | "vue"
                    | "svelte"
                    | "astro"
                    | "html"
                    | "mdx"
            )
        )
    }

    pub(super) fn scan_source(&self, source: &str) {
        if self.is_done() {
            return;
        }
        let source_lower = mask_font_face_blocks(&source.to_ascii_lowercase());
        for (idx, (_, family_lower)) in self.pairs.iter().enumerate() {
            if !self.found_flags[idx].load(std::sync::atomic::Ordering::Relaxed)
                && source_lower.contains(family_lower.as_str())
                && !self.found_flags[idx].swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                self.found_count
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    pub(super) fn finish(self) -> rustc_hash::FxHashSet<String> {
        self.pairs
            .into_iter()
            .enumerate()
            .filter_map(|(idx, (family, _))| {
                self.found_flags[idx]
                    .load(std::sync::atomic::Ordering::Relaxed)
                    .then_some(family)
            })
            .collect()
    }
}

/// Of the candidate unused `@font-face` families, the subset whose name appears
/// as a substring in some other source file (`.css`/`.scss`/`.sass`/`.less`,
/// JS/TS, or markup), OUTSIDE its own `@font-face` block. Such a family is
/// applied somewhere the structural `font-family` reference set cannot see (a
/// Tailwind v4 `--font-*` theme token in a `@theme` block lightningcss skips, a
/// `.scss` theme, a canvas/JS `fontFamily` assignment, an inline style), so it
/// is NOT dead.
#[cfg(test)]
fn font_families_referenced_in_source(
    candidates: &[fallow_output::UnusedFontFace],
    files: &[fallow_types::discover::DiscoveredFile],
    config: &ResolvedConfig,
    ignore_set: &globset::GlobSet,
) -> rustc_hash::FxHashSet<String> {
    let plan = FontFaceScanPlan::new(candidates);
    if plan.is_done() {
        return rustc_hash::FxHashSet::default();
    }
    files.par_iter().for_each(|file| {
        if plan.is_done() {
            return;
        }
        let path = &file.path;
        let extension = path.extension().and_then(|ext| ext.to_str());
        if !FontFaceScanPlan::is_target_extension(extension) {
            return;
        }
        let relative = path.strip_prefix(&config.root).unwrap_or(path);
        if ignore_set.is_match(relative) {
            return;
        }
        if let Ok(source) = std::fs::read_to_string(path) {
            plan.scan_source(&source);
        }
    });
    plan.finish()
}

/// Shortest global class worth reporting as unreferenced. Shorter names are
/// substring-prone (their literal appears inside many longer strings, so the
/// substring reference check already keeps them safe) and low-signal.
pub(super) const MIN_UNREF_CLASS_LEN: usize = 5;

/// Extract class-shaped tokens from quoted string literals (`'...'` / `"..."` /
/// `` `...` ``) in a source string and add them to `out`, crediting a name
/// applied outside a `class=` / `className=` attribute (a config-object
/// `className: 'leveret-toast'`, a helper `return "x-y"`, a JS inline-style
/// `animation: 'progress-indeterminate 1s'`).
///
/// `require_dash` controls strictness. For CLASS crediting it is `true`: only
/// compound (dash-bearing) tokens are taken, so a generic single word never
/// coincidentally credits a class and breaks the whole-sheet abstain that
/// protects classes used in a surface fallow cannot read (Phoenix `.heex`). For
/// KEYFRAME crediting it is `false` (the caller filters to actually-defined
/// keyframes, so over-extraction is inert), letting a single-word keyframe name
/// (`spin`, `jsanim`) be credited from a JS `animation:` string too.
fn record_quoted_class_tokens(
    content: &str,
    out: &mut rustc_hash::FxHashSet<String>,
    require_dash: bool,
    filter: Option<&rustc_hash::FxHashSet<&str>>,
) {
    for token in
        content.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
    {
        let shaped = token.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && !token.ends_with('-')
            && if require_dash {
                token.contains('-')
            } else {
                token.len() >= 3
            };
        if shaped && filter.is_none_or(|targets| targets.contains(token)) && !out.contains(token) {
            out.insert(token.to_owned());
        }
    }
}

pub(super) fn collect_quoted_class_tokens_filtered(
    source: &str,
    out: &mut rustc_hash::FxHashSet<String>,
    require_dash: bool,
    filter: Option<&rustc_hash::FxHashSet<&str>>,
) {
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let quote = bytes[i];
        if quote == b'"' || quote == b'\'' || quote == b'`' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != quote {
                j += 1;
            }
            if let Some(content) = source.get(start..j) {
                record_quoted_class_tokens(content, out, require_dash, filter);
            }
            i = j + 1;
        } else {
            i += 1;
        }
    }
}

/// Class names wrapped in a CSS Modules `:global(...)` selector. Such a class is
/// applied by code OUTSIDE this stylesheet, most often a third-party library's
/// runtime DOM that the module styles via an escape hatch (an antd
/// `.validatiemeldingenModal :global(.ant-modal-header)` override). The project's
/// own markup never writes that class, so it can never be credited and would
/// always surface as a (false) unreferenced-class candidate. `:global` is the
/// author's explicit "not locally scoped, applied elsewhere" marker, so excluding
/// these from the candidate set is semantically correct, not a heuristic guess.
///
/// Three forms are recognized: the function form `:global(.x)`, the Svelte 5
/// block form `:global { .x {} }`, and the selector form `div :global .x {}`,
/// where the rest of the selector up to `{` or `,` is global.
fn collect_global_scoped_classes(source: &str, out: &mut rustc_hash::FxHashSet<String>) {
    const MARKER: &str = ":global";
    // A `:global` word in a comment is prose, not a selector.
    let blanked = blank_block_comments(source);
    let source = blanked.as_str();
    let bytes = source.as_bytes();
    let mut i = 0;
    while let Some(rel) = source[i..].find(MARKER) {
        let after = i + rel + MARKER.len();
        i = match bytes.get(after) {
            Some(b'(') => collect_global_function(source, after + 1, out),
            Some(byte) if byte.is_ascii_whitespace() || *byte == b'{' => {
                collect_global_unparenthesized(source, after, out)
            }
            _ => after,
        };
    }
}

/// Replace each `/* ... */` comment with spaces of the same byte length, so
/// byte offsets into the result match the source. An unclosed comment runs to
/// the end of the source, as in CSS.
fn blank_block_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let comment_len = rest[start + 2..]
            .find("*/")
            .map_or(rest.len() - start, |end| end + 4);
        out.extend(std::iter::repeat_n(' ', comment_len));
        rest = &rest[start + comment_len..];
    }
    out.push_str(rest);
    out
}

/// Collect the classes of a `:global(...)` argument that starts at `open`.
/// Returns the index after the closing parenthesis.
fn collect_global_function(
    source: &str,
    open: usize,
    out: &mut rustc_hash::FxHashSet<String>,
) -> usize {
    let bytes = source.as_bytes();
    // Balance parentheses so a `:global(:is(.a, .b))` still closes correctly.
    let mut depth = 1usize;
    let mut j = open;
    while j < bytes.len() && depth > 0 {
        match bytes[j] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        j += 1;
    }
    let inner_end = j.saturating_sub(1).max(open);
    if let Some(inner) = source.get(open..inner_end) {
        extract_dotted_class_names(inner, out);
    }
    j.max(open)
}

/// Collect the classes of a `:global` marker without parentheses that ends at
/// `start`: a block (`:global { .x {} }`) or the rest of a selector
/// (`:global .x {}`). Returns the index where the scan continues.
fn collect_global_unparenthesized(
    source: &str,
    start: usize,
    out: &mut rustc_hash::FxHashSet<String>,
) -> usize {
    let rest = &source[start..];
    let Some(end) = rest.find(['{', ',', ';', '}']) else {
        return source.len();
    };
    let prelude = &rest[..end];
    if !prelude.trim().is_empty() {
        extract_dotted_class_names(prelude, out);
        return start + end;
    }
    if rest.as_bytes()[end] != b'{' {
        return start + end;
    }
    collect_global_block(source, start + end + 1, out)
}

/// Collect the classes in the rule selectors of a `:global { ... }` block whose
/// body starts at `open`. Declarations are skipped, so a value such as
/// `url(./a.png)` adds no class. Returns the index after the closing brace.
fn collect_global_block(
    source: &str,
    open: usize,
    out: &mut rustc_hash::FxHashSet<String>,
) -> usize {
    let bytes = source.as_bytes();
    let mut depth = 1usize;
    let mut segment_start = open;
    let mut j = open;
    while j < bytes.len() && depth > 0 {
        match bytes[j] {
            b'{' => {
                if let Some(selector) = source.get(segment_start..j) {
                    extract_dotted_class_names(selector, out);
                }
                depth += 1;
                segment_start = j + 1;
            }
            b'}' => {
                depth -= 1;
                segment_start = j + 1;
            }
            b';' => segment_start = j + 1,
            _ => {}
        }
        j += 1;
    }
    j
}

/// Push every `.class` token in a CSS selector fragment (the bare name, no dot)
/// into `out`. A class name is a dot followed by `[A-Za-z_-]` then any run of
/// `[A-Za-z0-9_-]`.
fn extract_dotted_class_names(selector: &str, out: &mut rustc_hash::FxHashSet<String>) {
    let bytes = selector.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'.' {
            let start = i + 1;
            if start < bytes.len()
                && (bytes[start].is_ascii_alphabetic() || matches!(bytes[start], b'_' | b'-'))
            {
                let mut j = start;
                while j < bytes.len()
                    && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'_' | b'-'))
                {
                    j += 1;
                }
                if let Some(name) = selector.get(start..j) {
                    out.insert(name.to_owned());
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
}

/// Whole-project CSS class surfaces shared by the markup candidate passes.
#[derive(Clone, Debug, Default)]
pub(super) struct CssClassInventory {
    pub(super) css_files: usize,
    pub(super) preprocessor_files: usize,
    pub(super) typo_target_classes: rustc_hash::FxHashSet<String>,
    pub(super) defined_classes: Vec<(String, Vec<(String, u32)>)>,
    /// A stylesheet or style block loads Tailwind (`@import "tailwindcss"`).
    pub(super) loads_tailwind: bool,
}

/// Collect both class surfaces in one parallel file pass. The typo-target set
/// includes every authored class from standalone stylesheets and
/// Astro/Vue/Svelte/HTML style blocks, `:global(...)` classes included. The
/// located standalone set powers the unreferenced-global-class check and omits
/// `:global(...)` selectors.
///
/// The typo-target surface is not narrowed by `changed_files` or workspace
/// roots. A definition in an unchanged file must still suppress an unresolved
/// reference. Only the health ignore filter applies.
#[derive(Clone, Copy)]
pub(super) struct ClassInventoryTarget {
    is_css: bool,
    is_preprocessor: bool,
    has_style_blocks: bool,
}

pub(super) fn class_inventory_target<'a>(
    file: &'a fallow_types::discover::DiscoveredFile,
    config: &ResolvedConfig,
    ignore_set: &globset::GlobSet,
) -> Option<(&'a std::path::Path, ClassInventoryTarget)> {
    let path = &file.path;
    let extension = path.extension().and_then(|ext| ext.to_str());
    let is_preprocessor = matches!(extension, Some("scss" | "sass" | "less"));
    let is_css = extension == Some("css");
    let has_style_blocks = matches!(extension, Some("astro" | "vue" | "svelte" | "html"));
    if !is_css && !is_preprocessor && !has_style_blocks {
        return None;
    }
    let relative = path.strip_prefix(&config.root).unwrap_or(path);
    if ignore_set.is_match(relative) {
        return None;
    }
    Some((
        relative,
        ClassInventoryTarget {
            is_css,
            is_preprocessor,
            has_style_blocks,
        },
    ))
}

pub(super) struct FileClassInventory {
    is_css: bool,
    is_preprocessor: bool,
    loads_tailwind: bool,
    typo_classes: Vec<String>,
    defined: Option<(String, Vec<(String, u32)>)>,
}

pub(super) fn scan_file_class_inventory_source(
    relative: &std::path::Path,
    target: ClassInventoryTarget,
    source: Option<&str>,
) -> FileClassInventory {
    use fallow_types::extract::ExportName;

    let mut item = FileClassInventory {
        is_css: target.is_css,
        is_preprocessor: target.is_preprocessor,
        loads_tailwind: false,
        typo_classes: Vec::new(),
        defined: None,
    };
    let Some(source) = source else {
        return item;
    };
    if target.has_style_blocks {
        let mut global_scoped = rustc_hash::FxHashSet::default();
        for style in fallow_extract::sfc::extract_sfc_styles(source) {
            item.loads_tailwind |= tailwind_utilities::stylesheet_loads_tailwind(&style.body);
            collect_global_scoped_classes(&style.body, &mut global_scoped);
            let is_style_scss = style
                .lang
                .as_deref()
                .is_some_and(|lang| matches!(lang, "scss" | "sass"));
            for export in
                fallow_extract::css::extract_css_module_exports(&style.body, is_style_scss)
            {
                if let ExportName::Named(name) = export.name {
                    item.typo_classes.push(name);
                }
            }
        }
        item.typo_classes.extend(global_scoped);
        return item;
    }
    item.loads_tailwind = tailwind_utilities::stylesheet_loads_tailwind(source);
    let mut global_scoped: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    collect_global_scoped_classes(source, &mut global_scoped);
    item.typo_classes.extend(global_scoped.iter().cloned());
    let mut seen: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    let mut classes: Vec<(String, u32)> = Vec::new();
    for export in fallow_extract::css::extract_css_module_exports(source, target.is_preprocessor) {
        let ExportName::Named(name) = export.name else {
            continue;
        };
        item.typo_classes.push(name.clone());
        if global_scoped.contains(&name) || !seen.insert(name.clone()) {
            continue;
        }
        let start = export.span.start as usize;
        let line = 1 + source
            .get(..start)
            .map_or(0, |s| s.bytes().filter(|&b| b == b'\n').count());
        classes.push((name, u32::try_from(line).unwrap_or(u32::MAX)));
    }
    if !classes.is_empty() {
        item.defined = Some((relative.to_string_lossy().replace('\\', "/"), classes));
    }
    item
}

pub(super) fn fold_file_class_inventory(
    item: FileClassInventory,
    inventory: &mut CssClassInventory,
) {
    if item.is_css {
        inventory.css_files += 1;
    } else if item.is_preprocessor {
        inventory.preprocessor_files += 1;
    }
    inventory.loads_tailwind |= item.loads_tailwind;
    inventory.typo_target_classes.extend(item.typo_classes);
    if let Some(defined) = item.defined {
        inventory.defined_classes.push(defined);
    }
}

fn scan_file_class_inventory(
    file: &fallow_types::discover::DiscoveredFile,
    config: &ResolvedConfig,
    ignore_set: &globset::GlobSet,
) -> Option<FileClassInventory> {
    let (relative, target) = class_inventory_target(file, config, ignore_set)?;
    let source = std::fs::read_to_string(&file.path).ok();
    Some(scan_file_class_inventory_source(
        relative,
        target,
        source.as_deref(),
    ))
}

pub(super) fn css_class_inventory(
    files: &[fallow_types::discover::DiscoveredFile],
    config: &ResolvedConfig,
    ignore_set: &globset::GlobSet,
) -> CssClassInventory {
    let per_file: Vec<FileClassInventory> = files
        .par_iter()
        .filter_map(|file| scan_file_class_inventory(file, config, ignore_set))
        .collect();

    let mut inventory = CssClassInventory::default();
    for item in per_file {
        fold_file_class_inventory(item, &mut inventory);
    }
    inventory
}

pub(super) fn finalize_unreferenced_css_classes(
    class_inventory: &CssClassInventory,
    published: &rustc_hash::FxHashSet<String>,
    config: &ResolvedConfig,
    workspaces: Option<&[fallow_config::WorkspaceInfo]>,
    reference_surface: &CssReferenceSurface,
    summary: &mut fallow_output::CssAnalyticsSummary,
) -> Vec<fallow_output::UnreferencedCssClass> {
    if class_inventory.defined_classes.is_empty() {
        return Vec::new();
    }
    let dependency_classes = DependencyClasses::load_with_workspaces(config, workspaces);
    let mut out: Vec<fallow_output::UnreferencedCssClass> = Vec::new();
    for (rel, classes) in &class_inventory.defined_classes {
        push_unreferenced_css_class_candidates(
            &mut out,
            rel,
            classes.clone(),
            published,
            &dependency_classes,
            reference_surface,
        );
    }
    sort_rows(&mut out, |a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.class.cmp(&b.class))
    });
    summary.unreferenced_css_classes = saturate_len(out.len());
    out
}

fn push_unreferenced_css_class_candidates(
    out: &mut Vec<fallow_output::UnreferencedCssClass>,
    rel: &str,
    classes: Vec<(String, u32)>,
    published: &rustc_hash::FxHashSet<String>,
    dependency_classes: &DependencyClasses,
    reference_surface: &CssReferenceSurface,
) {
    use fallow_output::{CssCandidateAction, UnreferencedCssClass};

    if published.contains(rel)
        || !classes
            .iter()
            .any(|(class, _)| reference_surface.references(class))
    {
        return;
    }
    for (class, line) in classes {
        if class.len() >= MIN_UNREF_CLASS_LEN
            && !reference_surface.references(&class)
            && !dependency_classes.covers(rel, &class)
        {
            out.push(UnreferencedCssClass {
                actions: vec![CssCandidateAction::verify_unreferenced_class(
                    &class,
                    reference_surface.template_extensions(),
                )],
                class,
                path: rel.to_string(),
                line,
            });
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap to keep reference-surface fixtures concise"
)]
mod tests {
    use super::*;
    use fallow_config::{FallowConfig, OutputFormat};
    use fallow_types::discover::{DiscoveredFile, FileId};

    fn global_classes(source: &str) -> Vec<String> {
        let mut out = rustc_hash::FxHashSet::default();
        collect_global_scoped_classes(source, &mut out);
        let mut classes: Vec<String> = out.into_iter().collect();
        classes.sort();
        classes
    }

    #[test]
    fn global_marker_inside_a_comment_marks_no_class() {
        assert!(global_classes("/* use :global here */\n.foo { color: red; }\n.bar {}").is_empty());
        assert_eq!(
            global_classes("/* :global */ .a {} :global(.b) {}"),
            vec!["b".to_string()]
        );
    }

    #[test]
    fn global_scoped_classes_cover_every_global_form() {
        assert_eq!(
            global_classes("nav :global(.fn-a:is(.fn-b)) { color: red; }"),
            ["fn-a", "fn-b"]
        );
        assert_eq!(
            global_classes("div :global .sel-a .sel-b, .local { color: red; }"),
            ["sel-a", "sel-b"]
        );
        assert_eq!(
            global_classes(
                ":global {\n  .blk-a { background: url(./img.png); }\n  \
                 .blk-b { margin: 0 } .blk-c:hover { .blk-d { color: red; } }\n}\n\
                 .local { color: blue; }"
            ),
            ["blk-a", "blk-b", "blk-c", "blk-d"]
        );
        assert!(global_classes(".local { color: red; }").is_empty());
    }

    #[test]
    fn font_family_scan_does_not_exit_early_when_one_family_repeats_across_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Vec::new();
        for idx in 0..32u32 {
            let path = dir.path().join(format!("src/f{idx}.ts"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let body = if idx == 31 {
                "export const font = 'RareDisplayFont';"
            } else {
                "export const font = 'CommonBodyFont';"
            };
            std::fs::write(&path, body).unwrap();
            files.push(DiscoveredFile {
                id: FileId(idx),
                path,
                size_bytes: u64::try_from(body.len()).unwrap(),
                metadata: None,
            });
        }
        let config = FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            OutputFormat::Human,
            4,
            true,
            true,
            None,
        );
        let candidates = vec![
            fallow_output::UnusedFontFace {
                family: "CommonBodyFont".to_owned(),
                path: "src/fonts.css".to_owned(),
                actions: Vec::new(),
            },
            fallow_output::UnusedFontFace {
                family: "RareDisplayFont".to_owned(),
                path: "src/fonts.css".to_owned(),
                actions: Vec::new(),
            },
        ];

        let found = font_families_referenced_in_source(
            &candidates,
            &files,
            &config,
            &globset::GlobSet::empty(),
        );
        assert!(found.contains("CommonBodyFont"));
        assert!(found.contains("RareDisplayFont"));
    }
}
