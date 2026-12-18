use super::*;

#[derive(Clone, Debug)]
pub(super) struct CssReferenceSurface {
    static_tokens: rustc_hash::FxHashSet<String>,
    dynamic_class_names: rustc_hash::FxHashSet<String>,
    dynamic_corpus: String,
    css_module_dot_properties: SortedPrefixLookup,
    css_module_bracket_properties: rustc_hash::FxHashSet<String>,
    dynamic_prefixes_reversed: SortedPrefixLookup,
    dynamic_literals: rustc_hash::FxHashSet<String>,
    /// Extensions of the server-side template files the surface read, sorted.
    template_extensions: Vec<String>,
}

#[derive(Clone, Debug, Default)]
struct SortedPrefixLookup {
    values: Vec<String>,
}

impl SortedPrefixLookup {
    fn new(mut values: Vec<String>) -> Self {
        values.sort_unstable();
        values.dedup();
        Self { values }
    }

    fn contains_prefix(&self, prefix: &str) -> bool {
        let index = self.values.partition_point(|value| value.as_str() < prefix);
        self.values
            .get(index)
            .is_some_and(|value| value.starts_with(prefix))
    }
}

/// Target-class filter for unreferenced CSS class scans without shared artifacts.
///
/// When present, the reference surface retains only tokens, aliases, prefixes,
/// and dynamic-literal windows that can affect the candidate CSS classes.
pub(super) struct CssReferenceTargetFilter<'a> {
    classes: rustc_hash::FxHashSet<&'a str>,
    plain_dynamic: rustc_hash::FxHashSet<&'a str>,
    aliases_len1: [bool; 128],
    aliases_by_prefix2: rustc_hash::FxHashMap<[u8; 2], Vec<String>>,
    aliases_exact: rustc_hash::FxHashSet<String>,
    need_dynamic_corpus: bool,
    need_dynamic_prefixes: bool,
}

impl<'a> CssReferenceTargetFilter<'a> {
    pub(super) fn from_inventory(
        inventory: &'a CssClassInventory,
        published: &rustc_hash::FxHashSet<String>,
    ) -> Self {
        let mut filter = Self {
            classes: rustc_hash::FxHashSet::default(),
            plain_dynamic: rustc_hash::FxHashSet::default(),
            aliases_len1: [false; 128],
            aliases_by_prefix2: rustc_hash::FxHashMap::default(),
            aliases_exact: rustc_hash::FxHashSet::default(),
            need_dynamic_corpus: false,
            need_dynamic_prefixes: false,
        };

        for (rel, file_classes) in &inventory.defined_classes {
            if published.contains(rel) {
                continue;
            }
            for (class, _) in file_classes {
                filter.register_class(class.as_str());
            }
        }
        filter
    }

    fn register_class(&mut self, s: &'a str) {
        if !self.classes.insert(s) {
            return;
        }
        if !s.bytes().all(is_class_name_byte) {
            self.need_dynamic_corpus = true;
        }
        if let Some(dash) = s.rfind('-') {
            self.need_dynamic_prefixes = true;
            if !s[..=dash].bytes().all(is_class_name_byte) {
                self.need_dynamic_corpus = true;
            }
        }
        if is_plain_dynamic_class_value(s) {
            self.plain_dynamic.insert(s);
        }
        if let Some(alias) = css_module_property_alias(s) {
            self.register_alias(alias);
        }
    }

    fn register_alias(&mut self, alias: String) {
        let bytes = alias.as_bytes();
        if bytes.len() == 1 && bytes[0].is_ascii() {
            self.aliases_len1[usize::from(bytes[0])] = true;
        } else if bytes.len() >= 2 {
            let key = [bytes[0], bytes[1]];
            let bucket = self.aliases_by_prefix2.entry(key).or_default();
            if !bucket.contains(&alias) {
                bucket.push(alias.clone());
            }
        }
        self.aliases_exact.insert(alias);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.classes.is_empty()
    }

    fn matches_dot_property(&self, prop: &str) -> bool {
        let bytes = prop.as_bytes();
        if let Some(&first) = bytes.first()
            && first.is_ascii()
            && self.aliases_len1[usize::from(first)]
        {
            return true;
        }
        if bytes.len() < 2 {
            return false;
        }
        self.aliases_by_prefix2
            .get(&[bytes[0], bytes[1]])
            .is_some_and(|aliases| aliases.iter().any(|alias| prop.starts_with(alias.as_str())))
    }
}

#[derive(Clone, Debug)]
struct FilteredDynamicWindow {
    file_order: usize,
    class: String,
    window: String,
    before_budget: u8,
    after_budget: u8,
}

#[derive(Clone, Debug)]
struct BoundarySlice {
    file_order: usize,
    head: String,
    tail: String,
    orig_len: usize,
}

/// Thread-local accumulator for parallel [`CssReferenceSurface`] construction.
#[derive(Clone, Debug, Default)]
pub(super) struct CssReferenceSurfacePartial {
    static_tokens: rustc_hash::FxHashSet<String>,
    dynamic_class_names: rustc_hash::FxHashSet<String>,
    dynamic_corpus: String,
    css_module_dot_properties: rustc_hash::FxHashSet<String>,
    css_module_bracket_properties: rustc_hash::FxHashSet<String>,
    dynamic_prefixes_reversed: rustc_hash::FxHashSet<String>,
    dynamic_interpolants: rustc_hash::FxHashSet<String>,
    filtered_dynamic_windows: Vec<FilteredDynamicWindow>,
    /// First and last 120 bytes of each scanned file when `plain_dynamic` is
    /// not empty. They preserve exact 120-byte cross-file boundary windows
    /// without keeping full file sources.
    boundary_slices: Vec<BoundarySlice>,
    /// `(file_index, source)` entries kept only when no target filter is active.
    unfiltered_sources: Vec<(usize, String)>,
    template_extensions: std::collections::BTreeSet<String>,
}

impl CssReferenceSurfacePartial {
    fn insert_static_token(&mut self, token: &str, filter: Option<&CssReferenceTargetFilter<'_>>) {
        if filter.is_none_or(|f| f.classes.contains(token)) && !self.static_tokens.contains(token) {
            self.static_tokens.insert(token.to_owned());
        }
    }

    fn record_dynamic_snippet(
        &mut self,
        snippet: &str,
        filter: Option<&CssReferenceTargetFilter<'_>>,
    ) {
        collect_class_name_tokens_into(
            snippet,
            &mut self.dynamic_class_names,
            filter.map(|f| &f.classes),
        );
        if filter.is_none_or(|f| f.need_dynamic_prefixes) {
            collect_dynamic_prefixes_into(snippet, &mut self.dynamic_prefixes_reversed);
        }
        if filter.is_none_or(|f| f.need_dynamic_corpus) {
            self.dynamic_corpus.push_str(snippet);
            self.dynamic_corpus.push('\n');
        }
    }

    fn record_source_properties_and_literals(
        &mut self,
        file_order: usize,
        source: &str,
        filter: Option<&CssReferenceTargetFilter<'_>>,
    ) {
        collect_css_module_properties_into(
            source,
            &mut self.css_module_dot_properties,
            &mut self.css_module_bracket_properties,
            filter,
        );
        match filter {
            Some(f) => {
                if !f.plain_dynamic.is_empty() {
                    let head = prefix_up_to_bytes(source, 120);
                    let tail = suffix_up_to_bytes(source, 120);
                    self.boundary_slices.push(BoundarySlice {
                        file_order,
                        head,
                        tail,
                        orig_len: source.len(),
                    });
                    collect_filtered_dynamic_literal_windows(
                        file_order,
                        source,
                        &f.plain_dynamic,
                        &mut self.filtered_dynamic_windows,
                    );
                }
            }
            None => {
                self.unfiltered_sources
                    .push((file_order, source.to_owned()));
            }
        }
    }

    pub(super) fn add_source_file(
        &mut self,
        file_order: usize,
        extension: &str,
        source: &str,
        pre_scanned: Option<&fallow_extract::css_classes::MarkupClassScan>,
        filter: Option<&CssReferenceTargetFilter<'_>>,
    ) {
        self.record_source_properties_and_literals(file_order, source, filter);
        let is_markup_surface = is_markup_source_extension(extension)
            || (matches!(extension, "js" | "mjs" | "cjs") && has_jsx_class_attribute(source));
        self.collect_dom_class_reference_surface(source, filter);
        if is_script_source_extension(extension) {
            self.collect_code_literal_reference_surface(source, filter);
        }
        if !is_markup_surface {
            return;
        }
        let owned_scan;
        let scan = if let Some(scan) = pre_scanned {
            scan
        } else {
            owned_scan = fallow_extract::css_classes::scan_markup_class_tokens(source);
            &owned_scan
        };
        for token in &scan.static_tokens {
            self.insert_static_token(&token.value, filter);
        }
        collect_quoted_class_tokens_filtered(
            source,
            &mut self.static_tokens,
            true,
            filter.map(|f| &f.classes),
        );
        if extension == "vue" {
            for class in fallow_extract::sfc_css::vue_transition_classes(source) {
                self.insert_static_token(&class, filter);
            }
        }
        if scan.has_dynamic {
            collect_dynamic_class_interpolants(source, &mut self.dynamic_interpolants);
            self.record_dynamic_snippet(source, filter);
        }
    }

    fn add_markdown_file(
        &mut self,
        file_order: usize,
        source: &str,
        filter: Option<&CssReferenceTargetFilter<'_>>,
    ) {
        self.record_source_properties_and_literals(file_order, source, filter);
        let scan = fallow_extract::css_classes::scan_markup_class_tokens(source);
        for token in &scan.static_tokens {
            self.insert_static_token(&token.value, filter);
        }
        collect_quoted_class_tokens_filtered(
            source,
            &mut self.static_tokens,
            true,
            filter.map(|f| &f.classes),
        );
        if scan.has_dynamic {
            collect_dynamic_class_interpolants(source, &mut self.dynamic_interpolants);
            self.record_dynamic_snippet(source, filter);
        }
    }

    fn add_template_file(
        &mut self,
        extension: String,
        source: &str,
        filter: Option<&CssReferenceTargetFilter<'_>>,
    ) {
        self.template_extensions.insert(extension);
        self.record_dynamic_snippet(source, filter);
    }

    fn collect_dom_class_reference_surface(
        &mut self,
        source: &str,
        filter: Option<&CssReferenceTargetFilter<'_>>,
    ) {
        let scan = fallow_extract::dom_classes::scan_dom_class_values(source);
        for token in scan.static_tokens {
            self.insert_static_token(&token, filter);
        }
        for value in scan.dynamic_values {
            collect_dynamic_class_interpolants(&value, &mut self.dynamic_interpolants);
            self.record_dynamic_snippet(&value, filter);
        }
    }

    fn collect_code_literal_reference_surface(
        &mut self,
        source: &str,
        filter: Option<&CssReferenceTargetFilter<'_>>,
    ) {
        let scan = scan_code_literal_classes(source);
        for token in scan.tokens {
            self.insert_static_token(&token, filter);
        }
        for prefix in scan.prefixes {
            let mut snippet = String::with_capacity(prefix.len() + 2);
            snippet.push_str(&prefix);
            snippet.push_str("${");
            self.record_dynamic_snippet(&snippet, filter);
        }
    }

    pub(super) fn merge(mut self, other: Self) -> Self {
        self.static_tokens.extend(other.static_tokens);
        self.dynamic_class_names.extend(other.dynamic_class_names);
        if !other.dynamic_corpus.is_empty() {
            self.dynamic_corpus.push_str(&other.dynamic_corpus);
        }
        self.css_module_dot_properties
            .extend(other.css_module_dot_properties);
        self.css_module_bracket_properties
            .extend(other.css_module_bracket_properties);
        self.dynamic_prefixes_reversed
            .extend(other.dynamic_prefixes_reversed);
        self.dynamic_interpolants.extend(other.dynamic_interpolants);
        self.filtered_dynamic_windows
            .extend(other.filtered_dynamic_windows);
        self.boundary_slices.extend(other.boundary_slices);
        self.unfiltered_sources.extend(other.unfiltered_sources);
        self.template_extensions.extend(other.template_extensions);
        self
    }

    pub(super) fn finish(mut self) -> CssReferenceSurface {
        let mut dynamic_literals = rustc_hash::FxHashSet::default();
        if !self.dynamic_interpolants.is_empty() {
            let interpolants: Vec<&str> = self
                .dynamic_interpolants
                .iter()
                .map(String::as_str)
                .collect();
            if !self.filtered_dynamic_windows.is_empty() {
                self.boundary_slices
                    .sort_unstable_by_key(|slice| slice.file_order);
                let pos_by_order: rustc_hash::FxHashMap<usize, usize> = self
                    .boundary_slices
                    .iter()
                    .enumerate()
                    .map(|(pos, slice)| (slice.file_order, pos))
                    .collect();
                for entry in &self.filtered_dynamic_windows {
                    if dynamic_literals.contains(&entry.class) {
                        continue;
                    }
                    let matched = interpolants
                        .iter()
                        .any(|name| contains_ignore_ascii_case(&entry.window, name))
                        || ((entry.before_budget > 0 || entry.after_budget > 0)
                            && pos_by_order.get(&entry.file_order).is_some_and(|&pos| {
                                let combined = stitch_boundary_window(
                                    &self.boundary_slices,
                                    pos,
                                    &entry.window,
                                    usize::from(entry.before_budget),
                                    usize::from(entry.after_budget),
                                );
                                interpolants
                                    .iter()
                                    .any(|name| contains_ignore_ascii_case(&combined, name))
                            }));
                    if matched {
                        dynamic_literals.insert(entry.class.clone());
                    }
                }
            }
            if !self.unfiltered_sources.is_empty() {
                self.unfiltered_sources
                    .sort_unstable_by_key(|(order, _)| *order);
                let sources = &self.unfiltered_sources;
                let extra = (0..sources.len())
                    .into_par_iter()
                    .fold(rustc_hash::FxHashSet::default, |mut acc, idx| {
                        let (_, source) = &sources[idx];
                        if sources.len() == 1 {
                            collect_dynamic_literals_into(source, &interpolants, &mut acc);
                        } else {
                            let stitched = stitch_unfiltered_source(sources, idx);
                            collect_dynamic_literals_into(&stitched, &interpolants, &mut acc);
                        }
                        acc
                    })
                    .reduce(rustc_hash::FxHashSet::default, |mut a, b| {
                        a.extend(b);
                        a
                    });
                dynamic_literals.extend(extra);
            }
        }

        let dot_properties: Vec<String> = self.css_module_dot_properties.into_iter().collect();
        let dynamic_prefixes_reversed: Vec<String> =
            self.dynamic_prefixes_reversed.into_iter().collect();

        CssReferenceSurface {
            static_tokens: self.static_tokens,
            dynamic_class_names: self.dynamic_class_names,
            dynamic_corpus: self.dynamic_corpus,
            css_module_dot_properties: SortedPrefixLookup::new(dot_properties),
            css_module_bracket_properties: self.css_module_bracket_properties,
            dynamic_prefixes_reversed: SortedPrefixLookup::new(dynamic_prefixes_reversed),
            dynamic_literals,
            template_extensions: self.template_extensions.into_iter().collect(),
        }
    }
}

impl CssReferenceSurface {
    pub(super) fn template_extensions(&self) -> &[String] {
        &self.template_extensions
    }

    pub(super) fn references(&self, class: &str) -> bool {
        self.static_tokens.contains(class)
            || self.dynamic_class_referenced(class)
            || self.css_module_property_referenced(class)
            || self.dynamic_prefix_referenced(class)
            || self.dynamic_literal_referenced(class)
    }

    fn dynamic_class_referenced(&self, class: &str) -> bool {
        if class.bytes().all(is_class_name_byte) {
            return self.dynamic_class_names.contains(class);
        }
        class_name_occurrences(&self.dynamic_corpus, class)
            .next()
            .is_some()
    }

    fn css_module_property_referenced(&self, class: &str) -> bool {
        let Some(alias) = css_module_property_alias(class) else {
            return false;
        };
        self.css_module_dot_properties.contains_prefix(&alias)
            || self.css_module_bracket_properties.contains(&alias)
    }

    fn dynamic_prefix_referenced(&self, class: &str) -> bool {
        let Some(dash) = class.rfind('-') else {
            return false;
        };
        let head = &class[..=dash];
        if head.bytes().all(is_class_name_byte) {
            let reversed: String = head.bytes().rev().map(char::from).collect();
            return self.dynamic_prefixes_reversed.contains_prefix(&reversed);
        }
        INTERP_MARKERS
            .iter()
            .any(|marker| self.dynamic_corpus.contains(&format!("{head}{marker}")))
    }

    fn dynamic_literal_referenced(&self, class: &str) -> bool {
        is_plain_dynamic_class_value(class) && self.dynamic_literals.contains(class)
    }
}

/// Text that follows a class prefix when the rest of the class is computed:
/// JavaScript template literals and concatenation, plus the `{{` echo of
/// template languages (`grid--{{ columns }}` in Liquid, Nunjucks, Blade).
const INTERP_MARKERS: [&str; 7] = ["${", "' +", "'+", "\" +", "\"+", "` +", "{{"];

fn css_module_property_alias(class: &str) -> Option<String> {
    if !class.contains('-') {
        return None;
    }
    let mut alias = String::with_capacity(class.len());
    let mut uppercase_next = false;
    for c in class.chars() {
        if c == '-' {
            uppercase_next = true;
            continue;
        }
        if uppercase_next {
            alias.extend(c.to_uppercase());
            uppercase_next = false;
        } else {
            alias.push(c);
        }
    }
    (alias != class && is_valid_js_property_ident(&alias)).then_some(alias)
}

fn is_valid_js_property_ident(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first == '$' || first.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c == '$' || c.is_ascii_alphanumeric())
}

fn is_plain_dynamic_class_value(class: &str) -> bool {
    class.len() >= MIN_UNREF_CLASS_LEN
        && class
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn class_name_occurrences<'a>(source: &'a str, class: &'a str) -> impl Iterator<Item = usize> + 'a {
    source.match_indices(class).filter_map(move |(offset, _)| {
        let before = source.as_bytes().get(offset.wrapping_sub(1)).copied();
        let after = source.as_bytes().get(offset + class.len()).copied();
        if before.is_some_and(is_class_name_byte) || after.is_some_and(is_class_name_byte) {
            None
        } else {
            Some(offset)
        }
    })
}

fn is_class_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

fn collect_class_name_tokens_into(
    source: &str,
    out: &mut rustc_hash::FxHashSet<String>,
    filter: Option<&rustc_hash::FxHashSet<&str>>,
) {
    let bytes = source.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        if !is_class_name_byte(bytes[start]) {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while bytes.get(end).is_some_and(|byte| is_class_name_byte(*byte)) {
            end += 1;
        }
        let token = &source[start..end];
        if filter.is_none_or(|targets| targets.contains(token)) && !out.contains(token) {
            out.insert(token.to_owned());
        }
        start = end;
    }
}

fn collect_css_module_properties_into(
    source: &str,
    dot_properties: &mut rustc_hash::FxHashSet<String>,
    bracket_properties: &mut rustc_hash::FxHashSet<String>,
    filter: Option<&CssReferenceTargetFilter<'_>>,
) {
    if let Some(f) = filter
        && f.aliases_exact.is_empty()
    {
        return;
    }
    let bytes = source.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'.'
            && bytes
                .get(i + 1)
                .is_some_and(|byte| is_js_identifier_start(*byte))
        {
            let start = i + 1;
            let mut end = start + 1;
            while bytes
                .get(end)
                .is_some_and(|byte| is_js_identifier_continue(*byte))
            {
                end += 1;
            }
            let prop = &source[start..end];
            if filter.is_none_or(|f| f.matches_dot_property(prop)) && !dot_properties.contains(prop)
            {
                dot_properties.insert(prop.to_owned());
            }
            i = end;
            continue;
        }
        if bytes[i] == b'[' && matches!(bytes.get(i + 1), Some(b'\'' | b'"')) {
            let quote = bytes[i + 1];
            let start = i + 2;
            let mut end = start;
            while bytes.get(end).is_some_and(|byte| *byte != quote) {
                end += 1;
            }
            if bytes.get(end) == Some(&quote)
                && bytes.get(end + 1) == Some(&b']')
                && let Some(prop) = source.get(start..end)
                && is_valid_js_property_ident(prop)
                && filter.is_none_or(|f| f.aliases_exact.contains(prop))
                && !bracket_properties.contains(prop)
            {
                bracket_properties.insert(prop.to_owned());
            }
        }
        i += 1;
    }
}

fn collect_dynamic_prefixes_into(source: &str, out: &mut rustc_hash::FxHashSet<String>) {
    let bytes = source.as_bytes();
    for marker in INTERP_MARKERS {
        for (end, _) in source.match_indices(marker) {
            let mut start = end;
            while start > 0 && is_class_name_byte(bytes[start - 1]) {
                start -= 1;
            }
            if start < end {
                let reversed: String = source[start..end].bytes().rev().map(char::from).collect();
                out.insert(reversed);
            }
        }
    }
}

fn stitch_unfiltered_source(sources: &[(usize, String)], idx: usize) -> String {
    let source = &sources[idx].1;
    let mut prefix_parts: Vec<&str> = Vec::new();
    let mut rem_before = 120usize;
    let mut cursor = idx;
    while rem_before > 0 && cursor > 0 {
        cursor -= 1;
        rem_before -= 1;
        if rem_before == 0 {
            prefix_parts.push("\n");
            break;
        }
        let prev = sources[cursor].1.as_str();
        let take = suffix_str_up_to_bytes(prev, rem_before);
        prefix_parts.push("\n");
        prefix_parts.push(take);
        rem_before = rem_before.saturating_sub(prev.len());
    }

    let mut stitched = String::with_capacity(source.len() + 244);
    for part in prefix_parts.into_iter().rev() {
        stitched.push_str(part);
    }
    stitched.push_str(source);

    let mut rem_after = 120usize;
    let mut next_cursor = idx + 1;
    while rem_after > 0 && next_cursor < sources.len() {
        stitched.push('\n');
        rem_after -= 1;
        if rem_after == 0 {
            break;
        }
        let next = sources[next_cursor].1.as_str();
        let take = prefix_str_up_to_bytes(next, rem_after);
        stitched.push_str(take);
        rem_after = rem_after.saturating_sub(next.len());
        next_cursor += 1;
    }
    stitched
}

fn stitch_boundary_window(
    boundary_slices: &[BoundarySlice],
    pos: usize,
    window: &str,
    before_budget: usize,
    after_budget: usize,
) -> String {
    let mut prefix_parts: Vec<&str> = Vec::new();
    let mut rem_before = before_budget;
    let mut cursor = pos;
    while rem_before > 0 && cursor > 0 {
        cursor -= 1;
        // One byte for the newline that separates adjacent files in the corpus.
        rem_before -= 1;
        if rem_before == 0 {
            prefix_parts.push("\n");
            break;
        }
        let prev = &boundary_slices[cursor];
        let take = suffix_str_up_to_bytes(&prev.tail, rem_before);
        prefix_parts.push("\n");
        prefix_parts.push(take);
        rem_before = rem_before.saturating_sub(prev.orig_len);
    }

    let mut combined = String::with_capacity(window.len() + before_budget + after_budget);
    for part in prefix_parts.into_iter().rev() {
        combined.push_str(part);
    }
    combined.push_str(window);

    let mut rem_after = after_budget;
    let mut next_cursor = pos + 1;
    while rem_after > 0 && next_cursor < boundary_slices.len() {
        combined.push('\n');
        rem_after -= 1;
        if rem_after == 0 {
            break;
        }
        let next = &boundary_slices[next_cursor];
        let take = prefix_str_up_to_bytes(&next.head, rem_after);
        combined.push_str(take);
        rem_after = rem_after.saturating_sub(next.orig_len);
        next_cursor += 1;
    }
    combined
}

fn prefix_str_up_to_bytes(source: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(source.len());
    while end > 0 && !source.is_char_boundary(end) {
        end -= 1;
    }
    &source[..end]
}

fn suffix_str_up_to_bytes(source: &str, max_bytes: usize) -> &str {
    let mut start = source.len().saturating_sub(max_bytes);
    while start < source.len() && !source.is_char_boundary(start) {
        start += 1;
    }
    &source[start..]
}

fn prefix_up_to_bytes(source: &str, max_bytes: usize) -> String {
    prefix_str_up_to_bytes(source, max_bytes).to_owned()
}

fn suffix_up_to_bytes(source: &str, max_bytes: usize) -> String {
    suffix_str_up_to_bytes(source, max_bytes).to_owned()
}

fn collect_filtered_dynamic_literal_windows(
    file_order: usize,
    source: &str,
    targets: &rustc_hash::FxHashSet<&str>,
    out: &mut Vec<FilteredDynamicWindow>,
) {
    let bytes = source.as_bytes();
    for (quote_offset, quote) in bytes.iter().copied().enumerate() {
        if !matches!(quote, b'\'' | b'"' | b'`') {
            continue;
        }
        let offset = quote_offset + 1;
        let mut end = offset;
        while bytes.get(end).is_some_and(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_')
        }) {
            end += 1;
        }
        let Some(class) = source.get(offset..end) else {
            continue;
        };
        if !targets.contains(class)
            || !matches!(
                bytes.get(end),
                Some(b'\'' | b'"' | b'`' | b',' | b';' | b')' | b']' | b'}')
            )
        {
            continue;
        }
        let before_budget = u8::try_from(120usize.saturating_sub(offset)).unwrap_or(120);
        let after_budget = u8::try_from((end + 120).saturating_sub(source.len())).unwrap_or(120);
        let mut window_start = offset.saturating_sub(120);
        while window_start < offset && !source.is_char_boundary(window_start) {
            window_start += 1;
        }
        let mut window_end = source.len().min(end + 120);
        while window_end > end && !source.is_char_boundary(window_end) {
            window_end -= 1;
        }
        if let Some(window) = source.get(window_start..window_end) {
            out.push(FilteredDynamicWindow {
                file_order,
                class: class.to_owned(),
                window: window.to_owned(),
                before_budget,
                after_budget,
            });
        }
    }
}

fn collect_dynamic_literals_into(
    source: &str,
    interpolants: &[&str],
    out: &mut rustc_hash::FxHashSet<String>,
) {
    let bytes = source.as_bytes();
    for (quote_offset, quote) in bytes.iter().copied().enumerate() {
        if !matches!(quote, b'\'' | b'"' | b'`') {
            continue;
        }
        let offset = quote_offset + 1;
        let mut end = offset;
        while bytes.get(end).is_some_and(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_')
        }) {
            end += 1;
        }
        let Some(class) = source.get(offset..end) else {
            continue;
        };
        if !is_plain_dynamic_class_value(class)
            || !matches!(
                bytes.get(end),
                Some(b'\'' | b'"' | b'`' | b',' | b';' | b')' | b']' | b'}')
            )
            || out.contains(class)
        {
            continue;
        }
        let mut window_start = offset.saturating_sub(120);
        while window_start < offset && !source.is_char_boundary(window_start) {
            window_start += 1;
        }
        let mut window_end = source.len().min(end + 120);
        while window_end > end && !source.is_char_boundary(window_end) {
            window_end -= 1;
        }
        let Some(window) = source.get(window_start..window_end) else {
            continue;
        };
        if interpolants
            .iter()
            .any(|name| contains_ignore_ascii_case(window, name))
        {
            out.insert(class.to_owned());
        }
    }
}

fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

fn collect_dynamic_class_interpolants(source: &str, out: &mut rustc_hash::FxHashSet<String>) {
    let bytes = source.as_bytes();
    let mut i = 0usize;
    while let Some(rel) = source.get(i..).and_then(|tail| tail.find("${")) {
        let start = i + rel + 2;
        let mut name_start = start;
        while bytes
            .get(name_start)
            .is_some_and(|b| b.is_ascii_whitespace())
        {
            name_start += 1;
        }
        let Some(first) = bytes.get(name_start).copied() else {
            break;
        };
        if !is_js_identifier_start(first) {
            i = start;
            continue;
        }
        let mut name_end = name_start + 1;
        while bytes
            .get(name_end)
            .is_some_and(|b| is_js_identifier_continue(*b))
        {
            name_end += 1;
        }
        let mut cursor = name_end;
        while bytes.get(cursor).is_some_and(|b| b.is_ascii_whitespace()) {
            cursor += 1;
        }
        if bytes.get(cursor) == Some(&b'}') {
            let name = &source[name_start..name_end];
            if !out.contains(name) {
                out.insert(name.to_owned());
            }
        }
        i = cursor.saturating_add(1);
    }
}

fn is_js_identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
}

fn is_js_identifier_continue(byte: u8) -> bool {
    is_js_identifier_start(byte) || byte.is_ascii_digit()
}

pub(super) fn is_css_reference_surface_source_target<'a>(
    file: &'a fallow_types::discover::DiscoveredFile,
    config: &ResolvedConfig,
    ignore_set: &globset::GlobSet,
) -> Option<&'a str> {
    let path = &file.path;
    let extension = path.extension().and_then(|ext| ext.to_str())?;
    if !matches!(extension, "js" | "ts" | "mjs" | "cjs") && !is_markup_source_extension(extension) {
        return None;
    }
    let relative = path.strip_prefix(&config.root).unwrap_or(path);
    if ignore_set.is_match(relative) {
        return None;
    }
    Some(extension)
}

pub(super) fn css_reference_surface(
    files: &[fallow_types::discover::DiscoveredFile],
    config: &ResolvedConfig,
    ignore_set: &globset::GlobSet,
) -> CssReferenceSurface {
    let markdown_offset = files.len();
    let (sources_partial, markdown_partial) = rayon::join(
        || {
            files
                .par_iter()
                .enumerate()
                .fold(
                    CssReferenceSurfacePartial::default,
                    |mut partial, (idx, file)| {
                        if let Some(ext) =
                            is_css_reference_surface_source_target(file, config, ignore_set)
                            && let Ok(source) = std::fs::read_to_string(&file.path)
                        {
                            partial.add_source_file(idx, ext, &source, None, None);
                        }
                        partial
                    },
                )
                .reduce(
                    CssReferenceSurfacePartial::default,
                    CssReferenceSurfacePartial::merge,
                )
        },
        || collect_markdown_reference_surface_partial(markdown_offset, config, ignore_set, None),
    );
    sources_partial.merge(markdown_partial).finish()
}

/// True when a `.js` file holds JSX: a `className` attribute after whitespace
/// whose value is a quoted string or an expression container. Such a file is a
/// markup surface, the same as a `.jsx` file. A DOM property assignment
/// (`el.className = ...`) does not count.
fn has_jsx_class_attribute(source: &str) -> bool {
    let bytes = source.as_bytes();
    source.match_indices("className=").any(|(start, attr)| {
        start
            .checked_sub(1)
            .is_some_and(|before| bytes[before].is_ascii_whitespace())
            && matches!(bytes.get(start + attr.len()), Some(b'{' | b'"' | b'\''))
    })
}

/// Source extensions whose files hold script code, where string literals
/// follow JavaScript syntax. Markdown and HTML hold prose quotes instead.
fn is_script_source_extension(extension: &str) -> bool {
    matches!(
        extension,
        "js" | "ts" | "mjs" | "cjs" | "jsx" | "tsx" | "vue" | "svelte" | "astro"
    )
}

/// Walks the project for Markdown and template files. The walk uses the
/// ignore-file rules of source discovery (`.gitignore`, `.ignore`, the global
/// gitignore), skips `ignorePatterns`, `health.ignore` and the build and
/// dependency directories, reads only regular files, and skips a file over
/// the `--max-file-size` limit.
enum MarkdownWalkTarget {
    Markdown(std::path::PathBuf),
    Template(std::path::PathBuf, String),
}

struct WalkedMarkdownTarget {
    target: MarkdownWalkTarget,
    oversized_on_disk: bool,
}

impl WalkedMarkdownTarget {
    fn path(&self) -> &std::path::PathBuf {
        match &self.target {
            MarkdownWalkTarget::Markdown(p) | MarkdownWalkTarget::Template(p, _) => p,
        }
    }
}

#[expect(
    clippy::filetype_is_file,
    reason = "only regular files are read: a FIFO or a device file can block the read"
)]
fn collect_markdown_walk_targets(
    config: &ResolvedConfig,
    ignore_set: &globset::GlobSet,
    split_paths: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> Vec<WalkedMarkdownTarget> {
    let root = config.root.clone();
    let mut builder = fallow_config::parallel_walk_builder(&config.root, move |entry| {
        let relative = entry
            .path()
            .strip_prefix(&root)
            .unwrap_or_else(|_| entry.path());
        !is_skipped_markdown_reference_path(relative)
    });
    builder.threads(config.threads);
    let targets = std::sync::Mutex::new(Vec::<WalkedMarkdownTarget>::new());
    builder.build_parallel().run(|| {
        let targets = &targets;
        Box::new(move |entry| {
            let Ok(entry) = entry else {
                return ignore::WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                return ignore::WalkState::Continue;
            }
            let path = entry.path();
            let relative = path.strip_prefix(&config.root).unwrap_or(path);
            if ignore_set.is_match(relative) || config.is_path_ignored(relative) {
                return ignore::WalkState::Continue;
            }
            let extension = path.extension().and_then(|ext| ext.to_str());
            let target = if matches!(extension, Some("md" | "mdx")) {
                MarkdownWalkTarget::Markdown(path.to_path_buf())
            } else if let Some(template_ext) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| {
                    fallow_config::template_markup_extension(name, &config.markup_extensions)
                })
            {
                MarkdownWalkTarget::Template(path.to_path_buf(), template_ext.to_owned())
            } else {
                return ignore::WalkState::Continue;
            };
            let oversized_on_disk = config.max_file_size_bytes.is_some_and(|limit| {
                entry
                    .metadata()
                    .is_ok_and(|metadata| metadata.len() > limit)
            });
            if oversized_on_disk && !split_paths.is_some_and(|set| set.contains(path)) {
                return ignore::WalkState::Continue;
            }
            if let Ok(mut guard) = targets.lock() {
                guard.push(WalkedMarkdownTarget {
                    target,
                    oversized_on_disk,
                });
            }
            ignore::WalkState::Continue
        })
    });
    let mut targets = targets.into_inner().unwrap_or_default();
    targets.sort_unstable_by(|a, b| a.path().cmp(b.path()));
    targets
}

pub(super) fn collect_markdown_reference_surface_partial(
    order_offset: usize,
    config: &ResolvedConfig,
    ignore_set: &globset::GlobSet,
    filter: Option<&CssReferenceTargetFilter<'_>>,
) -> CssReferenceSurfacePartial {
    collect_markdown_reference_surface_partial_split(order_offset, config, ignore_set, filter, None)
        .0
}

/// Collect markdown and template reference surfaces, optionally splitting out
/// paths in `split_paths` into the second partial so an in-memory base replay
/// can reuse the unchanged markdown surface and preserve walk order indices.
pub(super) fn collect_markdown_reference_surface_partial_split(
    order_offset: usize,
    config: &ResolvedConfig,
    ignore_set: &globset::GlobSet,
    filter: Option<&CssReferenceTargetFilter<'_>>,
    split_paths: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> (
    CssReferenceSurfacePartial,
    CssReferenceSurfacePartial,
    rustc_hash::FxHashMap<std::path::PathBuf, usize>,
) {
    let targets = collect_markdown_walk_targets(config, ignore_set, split_paths);
    let fold_target =
        |partial: &mut CssReferenceSurfacePartial, idx: usize, walked: &WalkedMarkdownTarget| {
            if walked.oversized_on_disk {
                return;
            }
            match &walked.target {
                MarkdownWalkTarget::Markdown(path) => {
                    if let Ok(source) = std::fs::read_to_string(path) {
                        partial.add_markdown_file(order_offset + idx, &source, filter);
                    }
                }
                MarkdownWalkTarget::Template(path, ext) => {
                    if let Ok(source) = std::fs::read_to_string(path) {
                        partial.add_template_file(ext.clone(), &source, filter);
                    }
                }
            }
        };
    let Some(split_paths) = split_paths else {
        let partial = targets
            .into_par_iter()
            .enumerate()
            .fold(
                CssReferenceSurfacePartial::default,
                |mut partial, (idx, walked)| {
                    fold_target(&mut partial, idx, &walked);
                    partial
                },
            )
            .reduce(
                CssReferenceSurfacePartial::default,
                CssReferenceSurfacePartial::merge,
            );
        return (
            partial,
            CssReferenceSurfacePartial::default(),
            rustc_hash::FxHashMap::default(),
        );
    };
    let mut split_walk_indices = rustc_hash::FxHashMap::default();
    for (idx, walked) in targets.iter().enumerate() {
        if let MarkdownWalkTarget::Markdown(path) = &walked.target
            && split_paths.contains(path)
        {
            split_walk_indices.insert(path.clone(), idx);
        }
    }
    let (unchanged, changed) = targets
        .into_par_iter()
        .enumerate()
        .fold(
            || {
                (
                    CssReferenceSurfacePartial::default(),
                    CssReferenceSurfacePartial::default(),
                )
            },
            |(mut unchanged, mut changed), (idx, walked)| {
                if split_paths.contains(walked.path()) {
                    fold_target(&mut changed, idx, &walked);
                } else {
                    fold_target(&mut unchanged, idx, &walked);
                }
                (unchanged, changed)
            },
        )
        .reduce(
            || {
                (
                    CssReferenceSurfacePartial::default(),
                    CssReferenceSurfacePartial::default(),
                )
            },
            |(u1, c1), (u2, c2)| (u1.merge(u2), c1.merge(c2)),
        );
    (unchanged, changed, split_walk_indices)
}

/// Fold in-memory base markdown sources into a reusable unchanged markdown
/// reference surface partial, keeping the exact walk visibility, size limit,
/// and `file_order` indices of `collect_markdown_walk_targets`.
pub(super) fn fold_markdown_source_overrides(
    mut unchanged: CssReferenceSurfacePartial,
    order_offset: usize,
    config: &ResolvedConfig,
    split_walk_indices: &rustc_hash::FxHashMap<std::path::PathBuf, usize>,
    base_markdown_sources: &rustc_hash::FxHashMap<std::path::PathBuf, String>,
    filter: Option<&CssReferenceTargetFilter<'_>>,
) -> CssReferenceSurfacePartial {
    let mut entries: Vec<(usize, &String)> = base_markdown_sources
        .iter()
        .filter_map(|(path, source)| {
            let &walk_idx = split_walk_indices.get(path)?;
            if config
                .max_file_size_bytes
                .is_some_and(|limit| source.len() as u64 > limit)
            {
                return None;
            }
            Some((walk_idx, source))
        })
        .collect();
    entries.sort_unstable_by_key(|(walk_idx, _)| *walk_idx);
    for (walk_idx, source) in entries {
        unchanged.add_markdown_file(order_offset + walk_idx, source, filter);
    }
    unchanged
}

fn is_skipped_markdown_reference_path(relative: &std::path::Path) -> bool {
    relative.components().any(|component| {
        let std::path::Component::Normal(name) = component else {
            return false;
        };
        matches!(
            name.to_str(),
            Some(
                "node_modules"
                    | ".git"
                    | ".next"
                    | ".nuxt"
                    | ".svelte-kit"
                    | "dist"
                    | "build"
                    | "target"
                    | "vendor"
                    | "coverage"
                    | ".turbo"
                    | ".cache"
                    | ".output"
                    | "out"
                    | ".venv"
                    | "storage"
            )
        )
    })
}

pub(super) fn is_markup_source_extension(extension: &str) -> bool {
    matches!(
        extension,
        "jsx" | "tsx" | "html" | "astro" | "vue" | "svelte" | "md" | "mdx"
    )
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

    fn reference_surface(sources: &[(&str, &str)]) -> CssReferenceSurface {
        let dir = tempfile::tempdir().unwrap();
        let files: Vec<DiscoveredFile> = sources
            .iter()
            .enumerate()
            .map(|(index, (relative, source))| {
                let path = dir.path().join(relative);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&path, source).unwrap();
                DiscoveredFile {
                    id: FileId(u32::try_from(index).unwrap()),
                    path,
                    size_bytes: u64::try_from(source.len()).unwrap(),
                    metadata: None,
                }
            })
            .collect();
        let config = FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        css_reference_surface(&files, &config, &globset::GlobSet::empty())
    }

    #[test]
    fn dynamic_reference_index_preserves_tokens_prefixes_and_boundaries() {
        let surface = reference_surface(&[
            ("src/state.ts", "export const state = 'selected';"),
            (
                "src/Card.tsx",
                r"
                    const className = ready ? 'reactive' : fallback;
                    const tone = 'danger';
                    export const Card = () => (
                        <div className={`${className} notice-${tone}`} />
                    );
                ",
            ),
        ]);

        assert!(surface.references("reactive"));
        assert!(surface.references("notice-danger"));
        assert!(surface.references("selected"));
        assert!(!surface.references("active"));
        assert!(!surface.references("other-danger"));
        assert!(!surface.references("selecting"));
    }

    #[test]
    fn template_files_are_dynamic_references_with_echo_prefixes() {
        let surface = reference_surface(&[
            (
                "sections/banner.liquid",
                "<div class=\"banner__content--{{ position }}\">{% render 'card-icon' %}</div>",
            ),
            (
                "resources/views/card.blade.php",
                "<div @class(['card-wrapper', 'card-wrapper--open' => $open])></div>",
            ),
            (
                "vendor/theme/menu.liquid",
                "<div class=\"vendor-menu\"></div>",
            ),
            ("notes/ignored.tpl", "<div class=\"custom-tpl\"></div>"),
            (".ignore", "drafts/\n"),
            ("drafts/menu.liquid", "<div class=\"draft-menu\"></div>"),
        ]);

        assert!(surface.references("banner__content--top"));
        assert!(surface.references("card-icon"));
        assert!(surface.references("card-wrapper"));
        assert!(surface.references("card-wrapper--open"));
        assert!(!surface.references("vendor-menu"));
        assert!(!surface.references("custom-tpl"));
        assert!(!surface.references("draft-menu"));
        assert!(!surface.references("banner__media"));
        assert_eq!(surface.template_extensions(), ["blade.php", "liquid"]);
    }

    #[test]
    fn css_module_property_index_preserves_conservative_prefix_matching() {
        let surface = reference_surface(&[(
            "src/styles.ts",
            r"
                export const primary = styles.buttonPrimaryExtra;
                export const navigation = styles['navigationItem'];
            ",
        )]);

        assert!(surface.references("button-primary"));
        assert!(surface.references("navigation-item"));
        assert!(!surface.references("button-secondary"));
        assert!(!surface.references("navigation-link"));
    }

    #[test]
    fn plain_ts_dom_class_apis_credit_only_their_values() {
        let surface = reference_surface(&[(
            "src/dom.ts",
            r"
                export const helper = 'panel-helper';
                export const build = (el: HTMLElement, kind: string) => {
                    el.className = 'panel-assigned';
                    el.classList.toggle(`panel-kind-${kind}`, true);
                    return { class: 'panel-object' };
                };
            ",
        )]);

        assert!(surface.references("panel-assigned"));
        assert!(surface.references("panel-object"));
        assert!(surface.references("panel-kind-wide"));
        assert!(!surface.references("panel-helper"));
    }

    #[test]
    fn js_file_with_jsx_is_a_markup_surface() {
        let surface = reference_surface(&[(
            "src/CodeBlock.js",
            r"
                const extra = 'code-block-extra';
                export const CodeBlock = () => <code className={styles.codeBlockLines} />;
            ",
        )]);

        assert!(surface.references("codeBlockLines"));
        assert!(surface.references("code-block-extra"));
    }

    #[test]
    fn markup_file_credits_dom_class_api_values() {
        // The quoted-token scan splits `gallery__item` at `_`. The DOM class
        // API value keeps the whole class.
        let surface = reference_surface(&[(
            "src/Gallery.tsx",
            r#"
                const attrs = { className: 'gallery__item' };
                export const Gallery = () => <figure className="gallery-frame" />;
            "#,
        )]);

        assert!(surface.references("gallery__item"));
        assert!(surface.references("gallery-frame"));
    }

    #[test]
    fn target_filtered_surface_matches_unfiltered_surface_across_boundaries() {
        let sources: &[(&str, &str)] = &[
            ("src/a_state.ts", "export const state = 'selected';"),
            ("src/b_gap.ts", "export const n = 1;"),
            (
                "src/c_card.tsx",
                r"
                    const className = ready ? 'reactive' : fallback;
                    const tone = 'danger';
                    export const primary = styles.buttonPrimaryExtra;
                    export const nav = styles['navigationItem'];
                    export const Card = () => (
                        <div className={`${className} notice-${tone} card-shell`} />
                    );
                ",
            ),
            (
                "src/d_far.ts",
                &format!("{}export const distant = 'distant';", " ".repeat(140)),
            ),
        ];
        let candidates = [
            "card-shell",
            "reactive",
            "notice-danger",
            "selected",
            "button-primary",
            "navigation-item",
            "distant",
            "unused-class",
            "other-danger",
        ];

        let unfiltered = reference_surface(sources);

        let candidate_strings: Vec<String> = candidates.iter().map(|s| (*s).to_owned()).collect();
        let inventory = CssClassInventory {
            css_files: 1,
            preprocessor_files: 0,
            typo_target_classes: rustc_hash::FxHashSet::default(),
            defined_classes: vec![(
                "src/styles.css".to_owned(),
                candidate_strings
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.clone(), u32::try_from(i + 1).unwrap()))
                    .collect(),
            )],
            loads_tailwind: false,
        };
        let published = rustc_hash::FxHashSet::default();
        let filter = CssReferenceTargetFilter::from_inventory(&inventory, &published);
        let mut partial = CssReferenceSurfacePartial::default();
        for (idx, (relative, source)) in sources.iter().enumerate() {
            let ext = std::path::Path::new(relative)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap();
            partial.add_source_file(idx, ext, source, None, Some(&filter));
        }
        let filtered = partial.finish();

        for class in candidates {
            assert_eq!(
                filtered.references(class),
                unfiltered.references(class),
                "filtered vs unfiltered mismatch for class `{class}`"
            );
        }
        assert!(filtered.references("selected"));
        assert!(!filtered.references("distant"));
        assert!(!filtered.references("unused-class"));
    }

    #[test]
    fn markup_keyframe_scan_skips_when_css_references_all_and_matches_when_needed() {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("src/App.tsx");
        std::fs::create_dir_all(src_path.parent().unwrap()).unwrap();
        std::fs::write(
            &src_path,
            "export const App = () => <div className=\"animate-[pulse-glow_1s_ease]\" />;",
        )
        .unwrap();
        let files = vec![DiscoveredFile {
            id: FileId(0),
            path: src_path,
            size_bytes: 72,
            metadata: None,
        }];
        let config = FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            OutputFormat::Human,
            1,
            true,
            true,
            None,
        );

        let empty_targets = rustc_hash::FxHashSet::default();
        assert!(
            collect_markup_keyframe_references_for(
                &files,
                &config,
                &globset::GlobSet::empty(),
                &empty_targets,
            )
            .is_empty()
        );

        let targets: rustc_hash::FxHashSet<&str> =
            ["pulse-glow", "unused-spin"].into_iter().collect();
        let found = collect_markup_keyframe_references_for(
            &files,
            &config,
            &globset::GlobSet::empty(),
            &targets,
        );
        assert!(found.contains("pulse-glow"));
        assert!(!found.contains("unused-spin"));
    }

    #[test]
    fn target_filtered_surface_preserves_single_byte_css_module_aliases() {
        let sources: &[(&str, &str)] = &[("src/styles.ts", "export const x = styles.Alert;")];
        let candidates = ["-a", "a----", "-b"];

        let unfiltered = reference_surface(sources);
        let inventory = CssClassInventory {
            css_files: 1,
            preprocessor_files: 0,
            typo_target_classes: rustc_hash::FxHashSet::default(),
            defined_classes: vec![(
                "src/styles.css".to_owned(),
                candidates
                    .iter()
                    .enumerate()
                    .map(|(i, c)| ((*c).to_owned(), u32::try_from(i + 1).unwrap()))
                    .collect(),
            )],
            loads_tailwind: false,
        };
        let published = rustc_hash::FxHashSet::default();
        let filter = CssReferenceTargetFilter::from_inventory(&inventory, &published);
        let mut partial = CssReferenceSurfacePartial::default();
        partial.add_source_file(0, "ts", sources[0].1, None, Some(&filter));
        let filtered = partial.finish();

        for class in candidates {
            assert_eq!(
                filtered.references(class),
                unfiltered.references(class),
                "single-byte alias mismatch for `{class}`"
            );
        }
        assert!(filtered.references("-a"));
        assert!(!filtered.references("-b"));
    }
}
