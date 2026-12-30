//! Structural CSS analytics computed from the parsed CSS syntax tree.
//!
//! `fallow health` consumes these on demand to surface specificity hotspots,
//! `!important` density, over-complex selectors, and deep nesting: the kind of
//! codebase-scale structural CSS slop that per-rule linters do not aggregate.
//! The metrics come from the same lightningcss parse used for CSS Module class
//! extraction. Callers gate by file extension: lightningcss parses standard CSS,
//! not Sass, so `.scss` sources are NOT passed here (with error recovery on,
//! Sass syntax recovers into a partial, inaccurate result rather than failing).
//! A hard parse failure yields `None`.

pub use crate::css_property_reads::{
    has_condition_property_syntax, preprocessor_custom_property_reads,
};

use cssparser::{Delimiter, Parser, ParserInput, parse_important, serialize_identifier};
use lightningcss::declaration::DeclarationBlock;
use lightningcss::printer::PrinterOptions;
use lightningcss::properties::animation::AnimationName;
use lightningcss::properties::box_shadow::BoxShadow;
use lightningcss::properties::custom::{
    CustomProperty, CustomPropertyName, Token, TokenOrValue, UnparsedProperty, Variable,
};
use lightningcss::properties::font::FontFamily;
use lightningcss::properties::grid::GridTemplateAreas;
use lightningcss::properties::{Property, PropertyId};
use lightningcss::rules::CssRule;
use lightningcss::rules::font_face::FontFaceProperty;
use lightningcss::rules::keyframes::KeyframesName;
use lightningcss::rules::nesting::NestedDeclarationsRule;
use lightningcss::rules::style::StyleRule;
use lightningcss::selector::{Component, Selector};
use lightningcss::stylesheet::{ParserOptions, StyleSheet};
use lightningcss::traits::{Parse, ToCss};
use lightningcss::values::color::CssColor;
use lightningcss::visitor::{Visit, VisitTypes, Visitor};
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::{
    CssAnalytics, CssCustomPropertyDefinition, CssDeclarationBlock, CssImportLayer, CssLayerImport,
    CssRawStyleValue, CssRuleMetric,
};

/// Selector component count above which a rule is considered over-complex.
const MAX_PLAIN_COMPLEXITY: u16 = 4;

/// Style-rule nesting depth at or above which a rule is recorded.
const NOTABLE_NESTING_DEPTH: u8 = 3;

/// Upper bound on per-file recorded rules. Compiled utility frameworks can emit
/// thousands of `!important` rules; the scalar aggregates stay accurate while
/// the per-rule finding list is capped to keep output and storage bounded.
pub const MAX_NOTABLE_RULES: usize = 500;

/// Minimum declaration count for a rule to be fingerprinted as a duplicate-block
/// candidate. Small blocks (e.g. `display: flex; align-items: center`) repeat
/// legitimately, so the floor keeps the signal a strong copy-paste indicator.
const MIN_BLOCK_DECLARATIONS: usize = 4;

/// Upper bound on per-file declaration-block fingerprints. The `MIN_BLOCK`
/// floor already bounds compiled utility CSS (whose rules are tiny), so this
/// only guards a pathological hand-written stylesheet.
pub const MAX_DECLARATION_BLOCKS: usize = 2000;

/// Upper bound on per-file located raw values. One noisy compiled stylesheet
/// should not dominate health or audit output.
pub const MAX_RAW_STYLE_VALUES: usize = 200;

/// Upper bound on cumulative cascade-layer name bytes recorded per stylesheet.
/// Prevents adversarial deeply nested or long-parent `@layer` blocks from
/// expanding memory quadratically.
const MAX_LAYER_BYTES: usize = 256 * 1024;

/// Mask for a single 10-bit CSS specificity component.
const SPECIFICITY_COMPONENT_MASK: u32 = 0x3FF;

/// Compute structural CSS analytics for a standard-CSS stylesheet source.
///
/// Returns `None` on a hard parse failure and on a stylesheet that nests
/// brackets too deep for the parser stack; with error recovery on,
/// individual malformed rules are skipped and the rest of the sheet still
/// contributes. Callers must gate by extension and NOT pass `.scss` sources:
/// Sass syntax is not standard CSS and recovers into an inaccurate partial
/// rather than `None`. Parsing runs in CSS Modules mode so `:local()` /
/// `:global()` selectors are understood.
#[must_use]
pub fn compute_css_analytics(source: &str) -> Option<CssAnalytics> {
    crate::parse_style_bounded(source, || {
        // Lightning CSS only parses lowercase var() as a variable. Keep its
        // normal path for fallbacks, and avoid copying ordinary stylesheets.
        if !crate::css::var_calls(source).any(|name| name != b"var") {
            return css_analytics_unbounded(source);
        }
        let mut input = cssparser::ParserInput::new(source);
        let mut normalized = source.to_owned();
        normalize_var_calls(&mut cssparser::Parser::new(&mut input), &mut normalized).ok()?;
        css_analytics_unbounded(&normalized)
    })
    .flatten()
}

// Walk tokens inside the existing stylesheet nesting guard. Only rewrite the
// three ASCII bytes of a function token, preserving strings and source offsets.
fn normalize_var_calls<'i>(
    parser: &mut cssparser::Parser<'i, '_>,
    source: &mut str,
) -> Result<(), cssparser::ParseError<'i, ()>> {
    use cssparser::Token as CssToken;
    loop {
        let start = parser.position().byte_index();
        match parser.next_including_whitespace_and_comments() {
            Ok(CssToken::Function(name)) => {
                if name.eq_ignore_ascii_case("var")
                    && let Some(raw) = source.get_mut(start..start + 3)
                    && raw.eq_ignore_ascii_case("var")
                {
                    raw.make_ascii_lowercase();
                }
            }
            Ok(
                CssToken::CurlyBracketBlock
                | CssToken::SquareBracketBlock
                | CssToken::ParenthesisBlock,
            ) => {}
            Ok(_) => continue,
            Err(_) => return Ok(()),
        }
        parser.parse_nested_block(|nested| normalize_var_calls(nested, source))?;
    }
}

/// Extract custom properties referenced by one `@container` prelude (both the
/// queried style property names and any `var()` references in its values),
/// attributing container style query reads to `line`.
#[must_use]
pub fn container_style_query_reads(prelude: &str, line: u32) -> (Vec<String>, Vec<(String, u32)>) {
    let synthetic = format!("{prelude}{{}}");
    let Some(analytics) = compute_css_analytics(&synthetic) else {
        return (Vec::new(), Vec::new());
    };
    let located = analytics
        .container_style_property_reads
        .into_iter()
        .map(|(name, _)| (name, line))
        .collect();
    (analytics.referenced_custom_properties, located)
}

fn css_analytics_unbounded(source: &str) -> Option<CssAnalytics> {
    let options = ParserOptions {
        error_recovery: true,
        css_modules: Some(lightningcss::css_modules::Config::default()),
        ..ParserOptions::default()
    };
    let mut stylesheet = StyleSheet::parse(source, options).ok()?;

    // Pass 1: walk the rule tree for structural metrics + font-size / z-index
    // design tokens (these are top-level declaration properties).
    let mut acc = Accumulator {
        source,
        ..Accumulator::default()
    };
    walk_rules(&stylesheet.rules.0, 0, &mut acc);

    // Pass 2: visit every color value (including colors nested inside shorthands
    // and gradients) for the design-token-sprawl signal. The visitor needs `&mut`,
    // so it runs after the immutable rule walk above.
    let mut collector = ValueCollector::default();
    let _ = collector.visit_stylesheet(&mut stylesheet);

    let mut analytics = acc.analytics;
    analytics.colors = sorted_vec(collector.colors);
    collector
        .referenced_custom_properties
        .extend(acc.referenced_custom_properties);
    analytics.referenced_custom_properties = sorted_vec(collector.referenced_custom_properties);
    let mut container_style_property_reads: Vec<(String, u32)> =
        acc.container_style_property_reads.into_iter().collect();
    container_style_property_reads.sort_unstable();
    analytics.container_style_property_reads = container_style_property_reads;
    let mut advisory_custom_property_reads = FxHashSet::default();
    crate::css_property_reads::collect_conditions(source, &mut advisory_custom_property_reads);
    analytics.advisory_custom_property_reads = sorted_vec(advisory_custom_property_reads);
    analytics.font_sizes = sorted_vec(acc.font_sizes);
    analytics.z_indexes = sorted_vec(acc.z_indexes);
    analytics.box_shadows = sorted_vec(acc.box_shadows);
    analytics.border_radii = sorted_vec(acc.border_radii);
    analytics.line_heights = sorted_vec(acc.line_heights);
    analytics.defined_custom_properties = sorted_vec(acc.defined_custom_properties);
    analytics.defined_keyframes = sorted_vec(acc.defined_keyframes);
    analytics.referenced_keyframes = sorted_vec(acc.referenced_keyframes);
    let mut keyframe_reference_lines: Vec<(String, u32)> =
        acc.keyframe_reference_lines.into_iter().collect();
    keyframe_reference_lines.sort_unstable();
    analytics.keyframe_reference_lines = keyframe_reference_lines;
    analytics.registered_custom_properties = sorted_vec(acc.registered_custom_properties);
    analytics.declared_layers = sorted_vec(acc.declared_layers);
    analytics.populated_layers = sorted_vec(acc.populated_layers);
    analytics.defined_font_faces = sorted_vec(acc.defined_font_faces);
    analytics.referenced_font_families = sorted_vec(acc.referenced_font_families);
    Some(analytics)
}

/// Working accumulator threaded through the rule walk: the structural analytics
/// plus the per-stylesheet sets of distinct `font-size` / `z-index` values.
#[derive(Default)]
struct Accumulator<'a> {
    source: &'a str,
    line_offsets: Option<Vec<u32>>,
    analytics: CssAnalytics,
    font_sizes: FxHashSet<String>,
    z_indexes: FxHashSet<String>,
    box_shadows: FxHashSet<String>,
    border_radii: FxHashSet<String>,
    line_heights: FxHashSet<String>,
    defined_custom_properties: FxHashSet<String>,
    referenced_custom_properties: FxHashSet<String>,
    container_style_property_reads: FxHashSet<(String, u32)>,
    defined_keyframes: FxHashSet<String>,
    referenced_keyframes: FxHashSet<String>,
    keyframe_reference_lines: FxHashMap<String, u32>,
    registered_custom_properties: FxHashSet<String>,
    declared_layers: FxHashSet<String>,
    populated_layers: FxHashSet<String>,
    layer_bytes: usize,
    layer_path: Vec<String>,
    anonymous_layer_depth: usize,
    defined_font_faces: FxHashSet<String>,
    referenced_font_families: FxHashSet<String>,
    raw_style_value_keys: FxHashSet<String>,
}

/// The concrete family name of a `font-family` value, or `None` for a generic
/// keyword (`serif`, `sans-serif`, `monospace`, ...), which is never an authored
/// `@font-face`.
fn font_family_name(family: &FontFamily<'_>) -> Option<String> {
    match family {
        // Render the family via ToCss and strip surrounding quotes so a declared
        // `font-family: "Inter"` and a referenced `font-family: Inter` normalize
        // to the same key.
        FontFamily::FamilyName(_) => family
            .to_css_string(PrinterOptions::default())
            .ok()
            .map(|s| s.trim_matches(['"', '\'']).to_string()),
        FontFamily::Generic(_) => None,
    }
}

/// Collects value-level design tokens via the lightningcss visitor: every
/// distinct color (including colors nested in shorthands like `border` /
/// `background` and gradients, not just standalone `color:` values) and every
/// `var()` custom-property reference.
#[derive(Default)]
struct ValueCollector {
    colors: FxHashSet<String>,
    referenced_custom_properties: FxHashSet<String>,
}

impl Visitor<'_> for ValueCollector {
    type Error = std::convert::Infallible;

    fn visit_types(&self) -> VisitTypes {
        VisitTypes::COLORS | VisitTypes::VARIABLES
    }

    fn visit_color(&mut self, color: &mut CssColor) -> Result<(), Self::Error> {
        if let Ok(rendered) = color.to_css_string(PrinterOptions::default()) {
            self.colors.insert(rendered);
        }
        Ok(())
    }

    fn visit_variable(&mut self, var: &mut Variable<'_>) -> Result<(), Self::Error> {
        self.referenced_custom_properties
            .insert(var.name.ident.0.to_string());
        if let Some(fallback) = &mut var.fallback {
            let mut nested = FallbackVariableCollector {
                referenced_custom_properties: &mut self.referenced_custom_properties,
            };
            let _ = fallback.visit(&mut nested);
        }
        Ok(())
    }
}

/// Visits only `var()` references inside a `Variable::fallback` token list so
/// fallback chains (`var(--a, var(--b))`) are credited without counting
/// fallback color literals (`var(--a, #fff)`) toward `unique_colors`.
struct FallbackVariableCollector<'a> {
    referenced_custom_properties: &'a mut FxHashSet<String>,
}

impl Visitor<'_> for FallbackVariableCollector<'_> {
    type Error = std::convert::Infallible;

    fn visit_types(&self) -> VisitTypes {
        VisitTypes::VARIABLES
    }

    fn visit_variable(&mut self, var: &mut Variable<'_>) -> Result<(), Self::Error> {
        self.referenced_custom_properties
            .insert(var.name.ident.0.to_string());
        var.visit_children(self)
    }
}

#[derive(Default)]
struct FirstRgbColorCollector {
    rgb: Option<(f64, f64, f64)>,
}

impl Visitor<'_> for FirstRgbColorCollector {
    type Error = std::convert::Infallible;

    fn visit_types(&self) -> VisitTypes {
        VisitTypes::COLORS
    }

    fn visit_color(&mut self, color: &mut CssColor) -> Result<(), Self::Error> {
        if self.rgb.is_none()
            && let CssColor::RGBA(rgba) = color
        {
            self.rgb = Some((
                f64::from(rgba.red),
                f64::from(rgba.green),
                f64::from(rgba.blue),
            ));
        }
        Ok(())
    }
}

/// Parse one CSS color value and return its sRGB channels when lightningcss can
/// normalize it to RGB. Supports hex, named colors, rgb(), hsl(), and hwb().
#[must_use]
pub fn parse_css_color_rgb(value: &str) -> Option<(f64, f64, f64)> {
    crate::parse_style_bounded(value, || css_color_rgb_unbounded(value)).flatten()
}

fn css_color_rgb_unbounded(value: &str) -> Option<(f64, f64, f64)> {
    if let Ok(color) = CssColor::parse_string(value)
        && let Some(rgb) = concrete_rgb(&color)
    {
        return Some(rgb);
    }
    if let Some(color) = parse_declaration_color(value)
        && let Some(rgb) = concrete_rgb(&color)
    {
        return Some(rgb);
    }
    parse_css_color_rgb_via_stylesheet(value)
}

fn concrete_rgb(color: &CssColor) -> Option<(f64, f64, f64)> {
    let CssColor::RGBA(rgba) = color else {
        return None;
    };
    Some((
        f64::from(rgba.red),
        f64::from(rgba.green),
        f64::from(rgba.blue),
    ))
}

fn parse_declaration_color(value: &str) -> Option<CssColor> {
    let mut input = ParserInput::new(value);
    let mut parser = Parser::new(&mut input);
    let color = parser
        .parse_until_before(Delimiter::Semicolon, |input| {
            let color = CssColor::parse(input)?;
            let _ = input.try_parse(parse_important);
            input.expect_exhausted()?;
            Ok(color)
        })
        .ok()?;
    if !parser.is_exhausted() {
        parser.expect_semicolon().ok()?;
        parser.expect_exhausted().ok()?;
    }
    Some(color)
}

fn parse_css_color_rgb_via_stylesheet(value: &str) -> Option<(f64, f64, f64)> {
    let source = format!(".x{{color:{value};}}");
    let options = ParserOptions {
        error_recovery: true,
        ..ParserOptions::default()
    };
    let mut stylesheet = StyleSheet::parse(&source, options).ok()?;
    let mut collector = FirstRgbColorCollector::default();
    let _ = collector.visit_stylesheet(&mut stylesheet);
    collector.rgb
}

fn sorted_vec(set: FxHashSet<String>) -> Vec<String> {
    let mut values: Vec<String> = set.into_iter().collect();
    values.sort_unstable();
    values
}

/// Recursively walk rules, tracking style-rule nesting depth. Grouping rules
/// (`@media` / `@supports` / `@container` / `@layer {}` / `@document` /
/// `@starting-style` / `@scope`) pass their nesting depth through unchanged;
/// only nesting INSIDE a style rule increases the depth.
fn walk_rules(rules: &[CssRule<'_>], depth: u8, acc: &mut Accumulator) {
    for rule in rules {
        match rule {
            CssRule::Style(style) => {
                record_style_rule(style, depth, acc);
                walk_rules(&style.rules.0, depth.saturating_add(1), acc);
            }
            CssRule::Media(rule) => walk_rules(&rule.rules.0, depth, acc),
            CssRule::Supports(rule) => walk_rules(&rule.rules.0, depth, acc),
            CssRule::Container(rule) => {
                if let Some(condition) = &rule.condition {
                    crate::css_container_style::collect_container_condition_custom_properties(
                        condition,
                        rule.loc.line.saturating_add(1),
                        &mut acc.referenced_custom_properties,
                        &mut acc.container_style_property_reads,
                    );
                }
                walk_rules(&rule.rules.0, depth, acc);
            }
            CssRule::LayerBlock(rule) => {
                // A named `@layer a { }` declares and populates `a` (qualified
                // by any enclosing named layer blocks). Ancestor layers are
                // matched against full populated paths during project analysis
                // so deep flat dotted names stay linear in memory.
                if let Some(name) = &rule.name {
                    let prev_len = acc.layer_path.len();
                    acc.layer_path
                        .extend(name.0.iter().map(|seg| serialize_layer_segment(seg)));
                    if acc.anonymous_layer_depth == 0 {
                        let full = acc.layer_path.join(".");
                        insert_bounded_layer(
                            full.clone(),
                            &mut acc.declared_layers,
                            &mut acc.layer_bytes,
                        );
                        insert_bounded_layer(full, &mut acc.populated_layers, &mut acc.layer_bytes);
                    }
                    walk_rules(&rule.rules.0, depth, acc);
                    acc.layer_path.truncate(prev_len);
                } else {
                    acc.anonymous_layer_depth += 1;
                    walk_rules(&rule.rules.0, depth, acc);
                    acc.anonymous_layer_depth -= 1;
                }
            }
            CssRule::MozDocument(rule) => walk_rules(&rule.rules.0, depth, acc),
            CssRule::StartingStyle(rule) => walk_rules(&rule.rules.0, depth, acc),
            CssRule::Scope(rule) => walk_rules(&rule.rules.0, depth, acc),
            CssRule::Nesting(rule) => {
                record_style_rule(&rule.style, depth, acc);
                walk_rules(&rule.style.rules.0, depth.saturating_add(1), acc);
            }
            _ => record_leaf_rule(rule, acc),
        }
    }
}

/// Record a rule that holds no nested style rules: declarations nested in a
/// style rule, layer order, registered properties, font faces and keyframes.
fn record_leaf_rule(rule: &CssRule<'_>, acc: &mut Accumulator) {
    match rule {
        CssRule::LayerStatement(stmt) => {
            // `@layer a, b, c;` declares ordering but populates nothing.
            if acc.anonymous_layer_depth == 0 {
                for name in &stmt.names {
                    let full = format_layer_name(&acc.layer_path, name);
                    insert_bounded_layer(full, &mut acc.declared_layers, &mut acc.layer_bytes);
                }
            }
        }
        CssRule::Import(import) => {
            // Top-level `@import` rules populate a named cascade layer when
            // `layer(name)` is present and carry layer context into imported
            // local stylesheets during project analysis.
            let layer = match &import.layer {
                None => CssImportLayer::Unlayered,
                Some(None) => CssImportLayer::Anonymous,
                Some(Some(name)) => {
                    let full = format_layer_name(&[], name);
                    insert_bounded_layer(
                        full.clone(),
                        &mut acc.declared_layers,
                        &mut acc.layer_bytes,
                    );
                    insert_bounded_layer(
                        full.clone(),
                        &mut acc.populated_layers,
                        &mut acc.layer_bytes,
                    );
                    CssImportLayer::Named(full)
                }
            };
            acc.analytics.layer_imports.push(CssLayerImport {
                url: import.url.to_string(),
                layer,
            });
        }
        CssRule::Property(prop) => {
            acc.registered_custom_properties
                .insert(prop.name.0.to_string());
        }
        CssRule::FontFace(font_face) => {
            for property in &font_face.properties {
                if let FontFaceProperty::FontFamily(family) = property
                    && let Some(name) = font_family_name(family)
                {
                    acc.defined_font_faces.insert(name);
                }
            }
        }
        CssRule::NestedDeclarations(nested) => record_nested_declarations(nested, acc),
        CssRule::Keyframes(keyframes) => {
            acc.defined_keyframes
                .insert(keyframes_name_string(&keyframes.name));
        }
        _ => {}
    }
}

fn insert_bounded_layer(name: String, set: &mut FxHashSet<String>, layer_bytes: &mut usize) {
    if set.contains(&name) {
        return;
    }
    let next = layer_bytes.saturating_add(name.len());
    if next > MAX_LAYER_BYTES {
        return;
    }
    *layer_bytes = next;
    set.insert(name);
}

/// CSS-serialize one cascade-layer identifier segment so literal dots inside
/// an escaped ident (`vendor\.reset`) stay distinct from hierarchy dots
/// (`vendor.reset`).
fn serialize_layer_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    let _ = serialize_identifier(segment, &mut out);
    out
}

fn format_layer_name(
    enclosing: &[String],
    name: &lightningcss::rules::layer::LayerName<'_>,
) -> String {
    let mut full = String::new();
    for segment in enclosing {
        if !full.is_empty() {
            full.push('.');
        }
        full.push_str(segment);
    }
    for segment in &name.0 {
        if !full.is_empty() {
            full.push('.');
        }
        let _ = serialize_identifier(segment, &mut full);
    }
    full
}

fn keyframes_name_string(name: &KeyframesName<'_>) -> String {
    match name {
        KeyframesName::Ident(ident) => ident.0.to_string(),
        KeyframesName::Custom(value) => value.to_string(),
    }
}

fn collect_animation_name(name: &AnimationName<'_>, out: &mut FxHashSet<String>) {
    if let AnimationName::Ident(ident) = name {
        out.insert(ident.0.to_string());
    }
}

fn record_style_rule(style: &StyleRule<'_>, depth: u8, acc: &mut Accumulator) {
    let normal = style.declarations.declarations.len();
    let important = style.declarations.important_declarations.len();
    let declaration_count = normal + important;

    let analytics = &mut acc.analytics;
    analytics.rule_count = analytics.rule_count.saturating_add(1);
    analytics.total_declarations = analytics
        .total_declarations
        .saturating_add(saturate_u32(declaration_count));
    analytics.important_declarations = analytics
        .important_declarations
        .saturating_add(saturate_u32(important));
    if declaration_count == 0 && !has_nested_declarations(&style.rules.0) {
        analytics.empty_rule_count = analytics.empty_rule_count.saturating_add(1);
    }
    analytics.max_nesting_depth = analytics.max_nesting_depth.max(depth);

    let (a, b, c, complexity) = rule_selector_metrics(style);
    let mut metric = CssRuleMetric {
        line: style.loc.line.saturating_add(1),
        col: style.loc.column,
        specificity_a: a,
        specificity_b: b,
        specificity_c: c,
        complexity,
        declaration_count: saturate_u16(declaration_count),
        important_count: saturate_u16(important),
        nesting_depth: depth,
        selector: String::new(),
    };

    if is_notable(&metric) {
        if analytics.notable_rules.len() < MAX_NOTABLE_RULES {
            metric.selector = style
                .selectors
                .to_css_string(PrinterOptions::default())
                .unwrap_or_default();
            analytics.notable_rules.push(metric);
        } else {
            analytics.notable_truncated = true;
        }
    }

    // Fingerprint the declaration block (sorted, !important-tagged) for cross-file
    // duplicate-block detection, gated on the minimum block size and a per-file cap.
    if declaration_count >= MIN_BLOCK_DECLARATIONS
        && analytics.declaration_blocks.len() < MAX_DECLARATION_BLOCKS
        && let Some(fingerprint) = declaration_block_fingerprint(style)
    {
        analytics.declaration_blocks.push(CssDeclarationBlock {
            fingerprint,
            line: style.loc.line.saturating_add(1),
            declaration_count: saturate_u16(declaration_count),
        });
    }

    collect_rule_property_tokens(&style.declarations, acc, style.loc.line.saturating_add(1));
}

/// Whether the child rules of a style rule hold declarations that apply to the
/// style rule itself. lightningcss stores a declaration after a nested rule
/// (`.a { &:hover {} color: red; }`) and a declaration in a nested at-rule
/// (`.a { @media (...) { color: red; } }`) as nested declarations, not in the
/// own block of the style rule. A nested style rule has its own selector, so
/// its declarations do not count here.
fn has_nested_declarations(rules: &[CssRule<'_>]) -> bool {
    rules.iter().any(|rule| match rule {
        CssRule::NestedDeclarations(nested) => !nested.declarations.is_empty(),
        CssRule::Media(rule) => has_nested_declarations(&rule.rules.0),
        CssRule::Supports(rule) => has_nested_declarations(&rule.rules.0),
        CssRule::Container(rule) => has_nested_declarations(&rule.rules.0),
        CssRule::LayerBlock(rule) => has_nested_declarations(&rule.rules.0),
        CssRule::StartingStyle(rule) => has_nested_declarations(&rule.rules.0),
        CssRule::Scope(rule) => has_nested_declarations(&rule.rules.0),
        _ => false,
    })
}

/// Fold bare declarations of a nested at-rule into the totals and token sets.
/// For `.a { @media (...) { animation: x 1s; } }`, lightningcss stores the
/// declarations inside the `@media` block as a nested-declarations rule with
/// no selector. Without this, a `@keyframes` that only such a block uses is
/// reported as unreferenced. The block is not a new style rule, so the rule
/// count and the per-rule metrics stay as they are.
fn record_nested_declarations(nested: &NestedDeclarationsRule<'_>, acc: &mut Accumulator) {
    let block = &nested.declarations;
    let important = block.important_declarations.len();
    let analytics = &mut acc.analytics;
    analytics.total_declarations = analytics
        .total_declarations
        .saturating_add(saturate_u32(block.declarations.len() + important));
    analytics.important_declarations = analytics
        .important_declarations
        .saturating_add(saturate_u32(important));
    collect_rule_property_tokens(block, acc, nested.loc.line.saturating_add(1));
}

/// Scan a rule's declarations (normal + `!important`) for design-token values,
/// custom-property definitions, and `@keyframes` / font-family references,
/// folding them into `acc`. Colors and `var()` references are collected
/// separately by the value visitor.
fn collect_rule_property_tokens(
    block: &DeclarationBlock<'_>,
    acc: &mut Accumulator,
    rule_line: u32,
) {
    for property in block
        .declarations
        .iter()
        .chain(block.important_declarations.iter())
    {
        collect_property_tokens(property, acc, rule_line);
        collect_raw_style_value(property, acc, rule_line);
    }
}

/// Fold a single declaration's design-token value, custom-property definition,
/// `@keyframes` reference, or font-family reference into `acc`.
fn collect_property_tokens(property: &Property<'_>, acc: &mut Accumulator, rule_line: u32) {
    match property {
        Property::FontSize(font_size) => {
            insert_rendered_css(font_size, &mut acc.font_sizes);
        }
        Property::ZIndex(z_index) => {
            insert_rendered_css(z_index, &mut acc.z_indexes);
        }
        // Shadow / radius / line-height tokens (design-token-sprawl axes).
        // The INNER value is serialized (not the property), so the vendor
        // prefix is dropped and `-webkit-box-shadow: X` collapses to the same
        // distinct value as `box-shadow: X` rather than inflating the count.
        Property::BoxShadow(shadows, _) => collect_box_shadow_tokens(shadows, acc),
        Property::BorderRadius(radius, _) => {
            insert_rendered_css(radius, &mut acc.border_radii);
        }
        Property::LineHeight(line_height) => {
            insert_rendered_css(line_height, &mut acc.line_heights);
        }
        Property::Custom(custom) => {
            collect_custom_property_tokens(custom, property, acc, rule_line);
        }
        Property::AnimationName(names, _) => {
            let mut found = FxHashSet::default();
            collect_animation_references(names, &mut found);
            record_keyframe_references(acc, found, rule_line);
        }
        Property::Animation(animations, _) => {
            let mut found = FxHashSet::default();
            for animation in animations {
                collect_animation_name(&animation.name, &mut found);
            }
            record_keyframe_references(acc, found, rule_line);
        }
        Property::Unparsed(unparsed) => {
            let mut found = FxHashSet::default();
            collect_unparsed_animation_references(unparsed, &mut found);
            record_keyframe_references(acc, found, rule_line);
        }
        Property::FontFamily(families) => {
            collect_font_family_references(families, &mut acc.referenced_font_families);
        }
        Property::Font(font) => {
            collect_font_family_references(&font.family, &mut acc.referenced_font_families);
        }
        _ => {}
    }
}

fn insert_rendered_css<T: ToCss>(value: &T, out: &mut FxHashSet<String>) {
    if let Ok(rendered) = value.to_css_string(PrinterOptions::default()) {
        out.insert(rendered);
    }
}

/// Whether `property` is a `grid-template-areas` with no rows. lightningcss
/// 1.0.0-alpha.72 closes an indent that it never opened when it prints one,
/// and the subtraction overflows.
fn is_empty_grid_template_areas(property: &Property<'_>) -> bool {
    matches!(
        property,
        Property::GridTemplateAreas(GridTemplateAreas::Areas { areas, .. }) if areas.is_empty()
    )
}

fn collect_raw_style_value(property: &Property<'_>, acc: &mut Accumulator, line: u32) {
    if acc.analytics.raw_style_values.len() >= MAX_RAW_STYLE_VALUES {
        return;
    }
    if is_empty_grid_template_areas(property) {
        return;
    }
    let Ok(rendered) = property.to_css_string(false, PrinterOptions::default()) else {
        return;
    };
    let Some((property_name, value)) = rendered.split_once(':') else {
        return;
    };
    let property_name = property_name.trim().to_ascii_lowercase();
    if property_name.starts_with("--") {
        return;
    }
    let value = value.trim().trim_end_matches(';').trim().to_string();
    let Some(axis) = raw_style_axis(&property_name, &value) else {
        return;
    };
    if !is_raw_style_literal(&value) {
        return;
    }
    let key = format!("{axis}:{property_name}:{value}:{line}");
    if !acc.raw_style_value_keys.insert(key) {
        return;
    }
    acc.analytics.raw_style_values.push(CssRawStyleValue {
        axis: axis.to_string(),
        property: property_name,
        value,
        line,
    });
}

fn raw_style_axis(property_name: &str, value: &str) -> Option<&'static str> {
    if property_name.contains("color") && looks_like_color_literal(value) {
        return Some("color");
    }
    match property_name {
        "font-size" => Some("font-size"),
        "line-height" => Some("line-height"),
        "border-radius"
        | "border-top-left-radius"
        | "border-top-right-radius"
        | "border-bottom-right-radius"
        | "border-bottom-left-radius" => Some("radius"),
        "box-shadow" | "text-shadow" => Some("shadow"),
        _ => None,
    }
}

fn is_raw_style_literal(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    if lower.contains("var(") || lower.contains("token(") || lower.contains("theme(") {
        return false;
    }
    if matches!(
        lower.as_str(),
        "0" | "none"
            | "normal"
            | "inherit"
            | "initial"
            | "unset"
            | "revert"
            | "currentcolor"
            | "transparent"
    ) {
        return false;
    }
    lower.chars().any(|ch| ch.is_ascii_digit()) || looks_like_color_literal(&lower)
}

fn looks_like_color_literal(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.starts_with('#')
        || lower.contains("rgb(")
        || lower.contains("rgba(")
        || lower.contains("hsl(")
        || lower.contains("hsla(")
        || lower.contains("oklch(")
        || lower.contains("color-mix(")
        || matches!(
            lower.as_str(),
            "red"
                | "blue"
                | "green"
                | "black"
                | "white"
                | "gray"
                | "grey"
                | "transparent"
                | "yellow"
                | "orange"
                | "purple"
                | "pink"
        )
}

fn collect_box_shadow_tokens(shadows: &[BoxShadow], acc: &mut Accumulator) {
    let rendered: Vec<String> = shadows
        .iter()
        .filter_map(|shadow| shadow.to_css_string(PrinterOptions::default()).ok())
        .collect();
    if !rendered.is_empty() && rendered.len() == shadows.len() {
        acc.box_shadows.insert(rendered.join(", "));
    }
}

/// Add the `@keyframes` names of one declaration to `acc`, with the first
/// rule line that references each name.
fn record_keyframe_references(acc: &mut Accumulator, names: FxHashSet<String>, rule_line: u32) {
    for name in names {
        acc.keyframe_reference_lines
            .entry(name.clone())
            .and_modify(|line| *line = (*line).min(rule_line))
            .or_insert(rule_line);
        acc.referenced_keyframes.insert(name);
    }
}

fn collect_animation_references(names: &[AnimationName<'_>], out: &mut FxHashSet<String>) {
    for name in names {
        collect_animation_name(name, out);
    }
}

/// The CSS-wide keywords plus `none`. In an `animation-name` list these are the
/// only identifiers that are not keyframe names.
const ANIMATION_NAME_KEYWORDS: &[&str] = &[
    "none",
    "initial",
    "inherit",
    "unset",
    "revert",
    "revert-layer",
];

/// Keywords that can fill a non-name slot of an `animation` shorthand layer.
/// The shorthand also rejects every keyword of [`ANIMATION_NAME_KEYWORDS`].
const ANIMATION_SHORTHAND_KEYWORDS: &[&str] = &[
    "linear",
    "ease",
    "ease-in",
    "ease-out",
    "ease-in-out",
    "step-start",
    "step-end",
    "infinite",
    "normal",
    "reverse",
    "alternate",
    "alternate-reverse",
    "forwards",
    "backwards",
    "both",
    "running",
    "paused",
    "auto",
    "replace",
    "add",
    "accumulate",
];

/// Credit the literal keyframe names in an `animation` / `animation-name`
/// declaration that lightningcss keeps as a raw token list because the value
/// contains `var()` or `env()`, for example
/// `animation: pulse var(--duration) ease` (issue #3349).
///
/// lightningcss also keeps an invalid value as raw tokens. The browser drops
/// such a declaration, so a value without `var()` or `env()` credits nothing.
/// In each comma-separated layer, a top-level identifier counts only when it
/// is the one non-keyword identifier of that layer, so a `var()` in the name
/// slot or an unknown keyword stays unresolved.
fn collect_unparsed_animation_references(
    unparsed: &UnparsedProperty<'_>,
    out: &mut FxHashSet<String>,
) {
    let is_shorthand = match unparsed.property_id {
        PropertyId::Animation(_) => true,
        PropertyId::AnimationName(_) => false,
        _ => return,
    };
    if !has_substitution(&unparsed.value.0) {
        return;
    }
    for layer in unparsed
        .value
        .0
        .split(|token| matches!(token, TokenOrValue::Token(Token::Comma)))
    {
        if let Some(name) = layer_animation_name(layer, is_shorthand) {
            out.insert(name);
        }
    }
}

/// Returns `true` when a token list holds a `var()` or `env()` at any depth.
fn has_substitution(tokens: &[TokenOrValue<'_>]) -> bool {
    tokens.iter().any(|token| match token {
        TokenOrValue::Var(_) | TokenOrValue::Env(_) => true,
        TokenOrValue::Function(function) => has_substitution(&function.arguments.0),
        _ => false,
    })
}

/// Returns the keyframe name of one animation layer when exactly one
/// top-level identifier in it is not a keyword.
fn layer_animation_name(layer: &[TokenOrValue<'_>], is_shorthand: bool) -> Option<String> {
    let is_keyword = |ident: &str| {
        ANIMATION_NAME_KEYWORDS
            .iter()
            .chain(if is_shorthand {
                ANIMATION_SHORTHAND_KEYWORDS.iter()
            } else {
                [].iter()
            })
            .any(|keyword| ident.eq_ignore_ascii_case(keyword))
    };
    let mut names = layer.iter().filter_map(|token| match token {
        TokenOrValue::Token(Token::Ident(ident)) if !is_keyword(ident) => Some(ident.to_string()),
        TokenOrValue::AnimationName(AnimationName::Ident(ident)) => Some(ident.0.to_string()),
        _ => None,
    });
    let name = names.next()?;
    names.next().is_none().then_some(name)
}

fn collect_font_family_references(families: &[FontFamily<'_>], out: &mut FxHashSet<String>) {
    for family in families {
        if let Some(name) = font_family_name(family) {
            out.insert(name);
        }
    }
}

/// Record a custom-property definition and credit any font-family string / ident
/// values referenced inside its raw token stream.
fn collect_custom_property_tokens(
    custom: &CustomProperty<'_>,
    property: &Property<'_>,
    acc: &mut Accumulator,
    rule_line: u32,
) {
    if let CustomPropertyName::Custom(name) = &custom.name {
        // Unescaped identifiers borrow the source. A decoded escape has no
        // source slice, so use its containing rule as the location.
        let line = acc
            .source
            .substr_range(name.0.as_ref())
            .and_then(|span| u32::try_from(span.start).ok())
            .map_or(rule_line, |offset| {
                let offsets = acc
                    .line_offsets
                    .get_or_insert_with(|| fallow_types::extract::compute_line_offsets(acc.source));
                fallow_types::extract::byte_offset_to_line_col(offsets, offset).0
            });
        let name = name.0.to_string();
        acc.analytics
            .custom_property_locations
            .push((name.clone(), line));
        acc.defined_custom_properties.insert(name.clone());
        if let Ok(rendered) = property.to_css_string(false, PrinterOptions::default())
            && let Some((_, value)) = rendered.split_once(':')
        {
            let value = value.trim().trim_end_matches(';').trim();
            if !value.is_empty() {
                acc.analytics
                    .custom_property_definitions
                    .push(CssCustomPropertyDefinition {
                        name,
                        value: value.to_string(),
                        line: rule_line,
                    });
            }
        }
    }
    // A custom-property value can REFERENCE a font family without a
    // `font-family:` declaration: a Tailwind v4 `--font-*` theme token
    // (`--font-display: "Departure Mono", monospace`) is the canonical
    // case. lightningcss's `Property::FontFamily` / `Property::Font`
    // arms above never see this (a `--*:` declaration is an opaque
    // token stream), so scan the raw tokens for string / ident values
    // and credit them as referenced families. Generic keywords
    // (`serif`, `monospace`) never appear in `defined_font_faces`, so
    // crediting them here is inert; the `unused_font_faces`
    // set-difference only ever drops a genuinely-declared family.
    for token in &custom.value.0 {
        if let TokenOrValue::Token(Token::String(value) | Token::Ident(value)) = token {
            acc.referenced_font_families.insert(value.to_string());
        }
    }
}

/// Fingerprint a rule's declaration block: serialize each declaration (tagging
/// `!important` ones, which lightningcss stores without the flag, so they do not
/// collide with their non-important twin), sort for order-insensitivity, join,
/// and xxh3-hash. Returns `None` if any declaration fails to serialize, so a
/// partial block is never fingerprinted (a false duplicate match would be worse
/// than missing one).
fn declaration_block_fingerprint(style: &StyleRule<'_>) -> Option<u64> {
    let block = &style.declarations;
    let mut parts: Vec<String> =
        Vec::with_capacity(block.declarations.len() + block.important_declarations.len());
    for decl in &block.declarations {
        parts.push(decl.to_css_string(false, PrinterOptions::default()).ok()?);
    }
    for decl in &block.important_declarations {
        // `important = true` renders the `!important` suffix, so a block with an
        // important declaration never collides with its non-important twin.
        parts.push(decl.to_css_string(true, PrinterOptions::default()).ok()?);
    }
    parts.sort_unstable();
    Some(xxhash_rust::xxh3::xxh3_64(parts.join(";").as_bytes()))
}

/// Return the rule's `(specificity_a, specificity_b, specificity_c, complexity)`
/// taking the most specific selector and the most complex selector across the
/// rule's selector list.
fn rule_selector_metrics(style: &StyleRule<'_>) -> (u16, u16, u16, u16) {
    let mut max_spec = 0u32;
    let mut a = 0u16;
    let mut b = 0u16;
    let mut c = 0u16;
    let mut complexity = 0u16;
    for selector in &style.selectors.0 {
        let spec = selector.specificity();
        if spec >= max_spec {
            max_spec = spec;
            a = specificity_component(spec, 20);
            b = specificity_component(spec, 10);
            c = specificity_component(spec, 0);
        }
        complexity = complexity.max(selector_complexity(selector));
    }
    (a, b, c, complexity)
}

fn specificity_component(specificity: u32, shift: u32) -> u16 {
    saturate_u16_u32((specificity >> shift) & SPECIFICITY_COMPONENT_MASK)
}

fn is_notable(metric: &CssRuleMetric) -> bool {
    metric.specificity_a >= 1
        || metric.complexity > MAX_PLAIN_COMPLEXITY
        || metric.important_count >= 1
        || metric.nesting_depth >= NOTABLE_NESTING_DEPTH
}

fn selector_complexity(selector: &Selector<'_>) -> u16 {
    let mut count = 0u16;
    count_components(selector, &mut count);
    count
}

fn count_components(selector: &Selector<'_>, count: &mut u16) {
    for component in selector.iter_raw_match_order() {
        *count = count.saturating_add(1);
        match component {
            Component::Is(list)
            | Component::Where(list)
            | Component::Has(list)
            | Component::Negation(list)
            | Component::Any(_, list) => {
                for nested in list.as_ref() {
                    count_components(nested, count);
                }
            }
            Component::Slotted(nested) | Component::Host(Some(nested)) => {
                count_components(nested, count);
            }
            Component::NthOf(data) => {
                for nested in data.selectors() {
                    count_components(nested, count);
                }
            }
            _ => {}
        }
    }
}

fn saturate_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn saturate_u16(value: usize) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

fn saturate_u16_u32(value: u32) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    fn analytics(source: &str) -> CssAnalytics {
        compute_css_analytics(source).expect("standard CSS parses")
    }

    #[test]
    fn recovers_partial_metrics_around_a_malformed_rule() {
        // Error recovery skips the broken rule and still records the valid one,
        // so a file with one bad rule is not lost wholesale.
        let a = analytics("#main { color: red; } @@@ broken @@@ .ok { color: blue; }");
        assert!(a.rule_count >= 1);
        assert!(a.notable_rules.iter().any(|r| r.specificity_a == 1));
    }

    #[test]
    fn counts_declarations_and_important() {
        let a = analytics(".a { color: red; width: 1px !important; }");
        assert_eq!(a.rule_count, 1);
        assert_eq!(a.total_declarations, 2);
        assert_eq!(a.important_declarations, 1);
    }

    #[test]
    fn id_selector_is_notable_with_specificity() {
        let a = analytics("#main { color: red; }");
        assert_eq!(a.notable_rules.len(), 1);
        let rule = &a.notable_rules[0];
        assert_eq!(rule.specificity_a, 1);
        assert_eq!(rule.specificity_b, 0);
        assert_eq!(rule.specificity_c, 0);
    }

    #[test]
    fn plain_class_rule_is_not_notable() {
        let a = analytics(".btn { color: red; }");
        assert!(a.notable_rules.is_empty(), "got {:?}", a.notable_rules);
        assert_eq!(a.rule_count, 1);
    }

    #[test]
    fn important_declaration_makes_rule_notable() {
        let a = analytics(".btn { color: red !important; }");
        assert_eq!(a.notable_rules.len(), 1);
        assert_eq!(a.notable_rules[0].important_count, 1);
    }

    #[test]
    fn empty_rule_counted() {
        let a = analytics(".a { } .b { color: red; }");
        assert_eq!(a.rule_count, 2);
        assert_eq!(a.empty_rule_count, 1);
    }

    #[test]
    fn complex_selector_is_notable() {
        // Five compound selectors joined by combinators exceeds the floor.
        let a = analytics("div > ul > li > a > span { color: red; }");
        assert_eq!(a.notable_rules.len(), 1);
        assert!(a.notable_rules[0].complexity > MAX_PLAIN_COMPLEXITY);
    }

    #[test]
    fn nesting_depth_tracked() {
        let a = analytics(".a { .b { .c { .d { color: red; } } } }");
        assert!(a.max_nesting_depth >= 3, "got {}", a.max_nesting_depth);
        // The depth-3 rule (`.d`) crosses the nesting floor.
        assert!(
            a.notable_rules
                .iter()
                .any(|r| r.nesting_depth >= NOTABLE_NESTING_DEPTH)
        );
    }

    #[test]
    fn specificity_takes_most_specific_selector_in_list() {
        let a = analytics("#id, .cls { color: red; }");
        assert_eq!(a.notable_rules.len(), 1);
        // `#id` (1,0,0) is more specific than `.cls` (0,1,0).
        assert_eq!(a.notable_rules[0].specificity_a, 1);
    }

    #[test]
    fn line_is_one_based() {
        let a = analytics("\n\n#main { color: red; }");
        assert_eq!(a.notable_rules[0].line, 3);
    }

    #[test]
    fn media_query_rules_walked() {
        let a = analytics("@media (min-width: 600px) { #main { color: red; } }");
        assert_eq!(a.rule_count, 1);
        assert_eq!(a.notable_rules.len(), 1);
        assert_eq!(a.notable_rules[0].specificity_a, 1);
    }

    #[test]
    fn collects_distinct_colors() {
        let a = analytics(".a { color: red; } .b { color: blue; } .c { color: red; }");
        assert_eq!(a.colors.len(), 2, "distinct colors deduped: {:?}", a.colors);
    }

    #[test]
    fn direct_color_parser_matches_stylesheet_parser_corpus() {
        let values = [
            // Hex and named colors.
            "#000",
            "#fff",
            "#f00",
            "#0f08",
            "#112233",
            "#11223344",
            "#abcdef",
            "#ABCDEF",
            "red",
            "rebeccapurple",
            "transparent",
            // Functional RGB syntax, alpha, and clamping.
            "rgb(255 0 0)",
            "rgb(100% 0% 0%)",
            "rgb(255, 0, 0)",
            "rgba(255, 0, 0, 0.5)",
            "rgba(255 0 0 / 0)",
            "rgba(255 0 0 / 1)",
            "rgb(255 0 0 / 25%)",
            "rgb(300 -10 0)",
            // HSL and HWB normalization.
            "hsl(0 100% 50%)",
            "hsl(120deg 100% 25% / 0.5)",
            "hsla(240, 100%, 50%, 25%)",
            "hwb(0 0% 0%)",
            "hwb(120 10% 20% / 50%)",
            // CSS whitespace and comments.
            " red ",
            "\t#f00\n",
            "rgb( 255  0  0 / .5 )",
            "r/**/ed",
            "rgb(255/**/ 0 0)",
            "/* before */ red /* after */",
            // Valid CSS colors that do not resolve to a concrete RGBA value.
            "currentColor",
            "CURRENTCOLOR",
            "CanvasText",
            "ButtonFace",
            "AccentColorText",
            "var(--brand)",
            "color-mix(in srgb, red 50%, blue)",
            "lab(50% 40 30)",
            "lch(50% 40 30)",
            "oklab(50% .1 .1)",
            "oklch(50% .1 30)",
            "color(display-p3 1 0 0)",
            // Malformed or trailing input.
            "",
            "#ff",
            "not-a-color",
            "rgb(255 0)",
            "red junk",
            "red, blue",
            "red !important junk",
            "red ! important junk",
            "red !important !important",
            "red,",
            // Declaration-level syntax accepted by the old wrapper.
            "red !important",
            "red ! important",
            "red ! IMPORTANT",
            "red !/**/important",
            "red/**/!important",
            "red ! important;",
            "red !important ;",
            "red !important; color: blue",
            "red !important; junk",
            "#f00!important",
            "red;",
            "red ; ",
            "red;;",
            "red; junk",
            "red; color: blue",
            "red; --custom: value",
            "red; :junk",
            // Error-recovery syntax that requires the stylesheet fallback.
            "not-a-color; color: blue",
            "var(--x); color: blue",
            "red; @media {}",
            "red; --x: }",
            "currentColor; color: blue",
            "CanvasText; color: blue",
            "lab(50% 40 30); color: blue",
            "color(display-p3 1 0 0); color: blue",
            "red; color: blue !important",
            "rgb(1 2 3); color: blue !important",
        ];

        let mismatches = values
            .into_iter()
            .filter_map(|value| {
                let direct = parse_css_color_rgb(value);
                let stylesheet = parse_css_color_rgb_via_stylesheet(value);
                (direct != stylesheet).then_some((value, direct, stylesheet))
            })
            .collect::<Vec<_>>();
        assert!(mismatches.is_empty(), "parser mismatches: {mismatches:#?}");
    }

    #[test]
    fn collects_colors_nested_in_shorthands() {
        // The color inside the `border` shorthand must be caught, not just the
        // standalone `background` color: that is the point of the value visitor.
        let a = analytics(".a { border: 1px solid green; background: yellow; }");
        assert!(
            a.colors.len() >= 2,
            "shorthand + standalone colors collected: {:?}",
            a.colors
        );
    }

    #[test]
    fn collects_distinct_font_sizes() {
        let a =
            analytics(".a { font-size: 14px; } .b { font-size: 14px; } .c { font-size: 1rem; }");
        assert_eq!(a.font_sizes.len(), 2, "got {:?}", a.font_sizes);
    }

    #[test]
    fn collects_located_raw_style_values_but_skips_tokenized_values() {
        let a = analytics(
            ".a { color: red; font-size: 14px; margin-top: 1rem; z-index: 10; color: transparent; }\n.b { border-radius: 6px; }",
        );
        assert!(
            a.raw_style_values
                .iter()
                .any(|value| value.axis == "color" && value.property == "color"),
            "raw color should be located: {:?}",
            a.raw_style_values
        );
        assert!(
            a.raw_style_values
                .iter()
                .any(|value| value.axis == "font-size" && value.value == "14px"),
            "raw font size should be located: {:?}",
            a.raw_style_values
        );
        assert!(
            a.raw_style_values
                .iter()
                .any(|value| value.axis == "radius" && value.line == 2),
            "raw radius should be located on the second rule: {:?}",
            a.raw_style_values
        );
        assert!(
            !a.raw_style_values
                .iter()
                .any(|value| value.property == "margin-top"),
            "layout spacing should not be a raw-value candidate: {:?}",
            a.raw_style_values
        );
        assert!(
            !a.raw_style_values
                .iter()
                .any(|value| value.property == "z-index"),
            "z-index should stay a scale summary, not an audit candidate: {:?}",
            a.raw_style_values
        );
        assert!(
            !a.raw_style_values
                .iter()
                .any(|value| value.value == "transparent"),
            "transparent should behave like a reset keyword: {:?}",
            a.raw_style_values
        );
    }

    #[test]
    fn collects_distinct_z_indexes() {
        let a = analytics(".a { z-index: 10; } .b { z-index: 10; } .c { z-index: 999; }");
        assert_eq!(a.z_indexes.len(), 2, "got {:?}", a.z_indexes);
    }

    #[test]
    fn collects_defined_and_referenced_custom_properties() {
        let a = analytics(":root { --brand: red; --unused: blue; }\n.a { color: var(--brand); }");
        assert!(
            a.defined_custom_properties.contains(&"--brand".to_string()),
            "defined: {:?}",
            a.defined_custom_properties
        );
        assert!(
            a.defined_custom_properties
                .contains(&"--unused".to_string())
        );
        assert!(
            a.referenced_custom_properties
                .contains(&"--brand".to_string()),
            "referenced: {:?}",
            a.referenced_custom_properties
        );
        assert!(
            !a.referenced_custom_properties
                .contains(&"--unused".to_string()),
            "--unused has no var() reference"
        );
    }

    #[test]
    fn mixed_case_var_preserves_the_property_name() {
        let a = analytics(
            r#":root { --Brand: red; --brand: blue; }
            a { color: VAR( --Brand , red); width: calc(1px + vAr(--gap));
                content: "Var(--string)"; --other: myVAR(--suffix); }"#,
        );
        assert_eq!(a.referenced_custom_properties, ["--Brand", "--gap"]);
    }

    #[test]
    fn mixed_case_var_normalizes_nested_calls_only() {
        let source = r#"a { --x: VAR(--A, VaR(--b)); content: "VAR(--text)"; --y: myVAR(--c); }"#;
        let mut input = cssparser::ParserInput::new(source);
        let mut normalized = source.to_owned();
        normalize_var_calls(&mut cssparser::Parser::new(&mut input), &mut normalized).unwrap();
        assert_eq!(
            normalized,
            r#"a { --x: var(--A, var(--b)); content: "VAR(--text)"; --y: myVAR(--c); }"#
        );
    }

    #[test]
    fn keyframe_references_have_the_line_of_the_first_rule() {
        let a = analytics(
            ".a {\n  color: red;\n}\n\n.toast {\n  animation: fade-in 1s;\n}\n\
             .b { animation-name: fade-in, spin; }\n",
        );
        assert_eq!(
            a.keyframe_reference_lines,
            vec![("fade-in".to_string(), 5), ("spin".to_string(), 8)]
        );
    }

    #[test]
    fn collects_defined_and_referenced_keyframes() {
        let a = analytics(
            "@keyframes spin { from {} to {} }\n@keyframes unused { from {} }\n.a { animation-name: spin; }",
        );
        assert!(a.defined_keyframes.contains(&"spin".to_string()));
        assert!(a.defined_keyframes.contains(&"unused".to_string()));
        assert!(a.referenced_keyframes.contains(&"spin".to_string()));
        assert!(
            !a.referenced_keyframes.contains(&"unused".to_string()),
            "no animation references `unused`"
        );
    }

    #[test]
    fn declarations_in_nested_at_rule_reference_keyframes() {
        // Native nesting: an `@media` block inside a style rule holds bare
        // declarations, which lightningcss stores as nested declarations.
        let a = analytics(
            ".pulse {\n  animation: moving 1s ease-out;\n  @media (prefers-reduced-motion: reduce) {\n    animation: still 1s step-end !important;\n  }\n}\n\
             @keyframes moving { from { opacity: 0; } to { opacity: 1; } }\n\
             @keyframes still { from, to { opacity: 1; } }",
        );
        assert_eq!(
            a.referenced_keyframes,
            vec!["moving".to_string(), "still".to_string()]
        );
        assert_eq!(a.total_declarations, 2);
        assert_eq!(a.important_declarations, 1);
    }

    #[test]
    fn declarations_after_nested_rule_count_as_rule_declarations() {
        // A declaration after a nested rule is stored as nested declarations
        // in the parent rule. The parent rule is not empty.
        let a = analytics(
            ".c {\n  &:hover { color: blue; }\n  animation: fade 1s;\n  font-family: Brand, sans-serif;\n}\n\
             .empty {}\n\
             @keyframes fade { from { opacity: 0; } }",
        );
        assert_eq!(a.referenced_keyframes, vec!["fade".to_string()]);
        assert!(
            a.referenced_font_families.contains(&"Brand".to_string()),
            "{:?}",
            a.referenced_font_families
        );
        assert_eq!(a.total_declarations, 3);
        assert_eq!(a.empty_rule_count, 1);
    }

    #[test]
    fn rule_with_only_nested_at_rule_declarations_is_not_empty() {
        // The `@media` declarations apply to `.a`. A nested style rule has its
        // own selector, so `.b` with only `&:hover` stays empty.
        let a = analytics(
            ".a {\n  @media (min-width: 1px) {\n    color: red;\n  }\n}\n\
             .b {\n  &:hover { color: blue; }\n}",
        );
        assert_eq!(a.empty_rule_count, 1);
    }

    #[test]
    fn nested_at_rule_defines_custom_properties() {
        let a = analytics(
            ".a {\n  color: red;\n  @supports (display: grid) {\n    --gap: 2rem;\n  }\n}",
        );
        assert!(
            a.defined_custom_properties.contains(&"--gap".to_string()),
            "{:?}",
            a.defined_custom_properties
        );
    }

    #[test]
    fn animation_shorthand_references_keyframes() {
        let a = analytics("@keyframes pulse { from {} }\n.a { animation: pulse 1s infinite; }");
        assert!(
            a.referenced_keyframes.contains(&"pulse".to_string()),
            "referenced: {:?}",
            a.referenced_keyframes
        );
    }

    #[test]
    fn animation_shorthand_with_var_references_keyframes() {
        // A `var()` in the shorthand makes lightningcss keep the declaration as
        // an unparsed token list. The literal name must still be credited.
        let a = analytics(
            "@keyframes pulse { from {} }\n\
             .a { animation: pulse var(--duration) ease; }",
        );
        assert_eq!(a.referenced_keyframes, vec!["pulse".to_string()]);
    }

    #[test]
    fn animation_shorthand_with_var_credits_each_comma_layer() {
        let a = analytics(
            "@keyframes fade { from {} }\n@keyframes slide { from {} }\n\
             .a { animation: fade 1s infinite, slide var(--d) cubic-bezier(0, 0, 1, 1) both; }\n\
             .b { -webkit-animation: fade var(--d); }",
        );
        assert_eq!(
            a.referenced_keyframes,
            vec!["fade".to_string(), "slide".to_string()]
        );
    }

    #[test]
    fn var_in_animation_name_position_stays_unresolved() {
        let a = analytics(
            "@keyframes pulse { from {} }\n\
             .a { animation: var(--name) 1s ease-in-out infinite alternate both; }\n\
             .b { animation-name: var(--other); }",
        );
        assert!(
            a.referenced_keyframes.is_empty(),
            "no literal name: {:?}",
            a.referenced_keyframes
        );
    }

    #[test]
    fn invalid_animation_value_credits_no_keyframe() {
        // An invalid value also reaches the unparsed path. The browser drops
        // the declaration, so no name in it counts as a reference.
        let a = analytics(
            "@keyframes spin { from {} }\n\
             .a { animation: spin 1s smooth; }\n\
             .b { animation: spin 1x; }",
        );
        assert!(
            a.referenced_keyframes.is_empty(),
            "invalid values credit nothing: {:?}",
            a.referenced_keyframes
        );
    }

    #[test]
    fn ambiguous_var_layer_credits_no_keyframe() {
        // Two non-keyword identifiers in one layer leave the name unknown.
        let a = analytics(".a { animation: spin var(--d) smooth, fade var(--d); }");
        assert_eq!(a.referenced_keyframes, vec!["fade".to_string()]);
    }

    #[test]
    fn animation_composition_keywords_are_not_names() {
        let a = analytics(".a { animation: x var(--d) replace add accumulate; }");
        assert_eq!(a.referenced_keyframes, vec!["x".to_string()]);
    }

    #[test]
    fn var_nested_in_function_reaches_the_name() {
        let a = analytics(".a { animation: pulse calc(var(--d) * 2) ease; }");
        assert_eq!(a.referenced_keyframes, vec!["pulse".to_string()]);
    }

    #[test]
    fn animation_name_list_with_var_credits_easing_named_keyframe() {
        // In `animation-name`, only `none` and the CSS-wide keywords are not
        // names, so a keyframe called `ease` counts.
        let a = analytics(
            "@keyframes ease { from {} }\n\
             .a { animation-name: var(--x), ease, none, inherit; }",
        );
        assert_eq!(a.referenced_keyframes, vec!["ease".to_string()]);
    }

    #[test]
    fn fingerprints_blocks_at_floor_order_insensitive() {
        // Two 4-declaration rules with the same declarations in different order
        // share a fingerprint; a 3-declaration rule is below the floor and is
        // not fingerprinted.
        let a = analytics(
            ".x { color: red; margin: 1px; padding: 2px; top: 3px; }\n\
             .y { top: 3px; padding: 2px; margin: 1px; color: red; }\n\
             .z { color: red; margin: 1px; padding: 2px; }\n",
        );
        assert_eq!(
            a.declaration_blocks.len(),
            2,
            "two 4-decl rules fingerprinted, the 3-decl one skipped: {:?}",
            a.declaration_blocks
        );
        assert_eq!(
            a.declaration_blocks[0].fingerprint, a.declaration_blocks[1].fingerprint,
            "same declarations in different order share a fingerprint"
        );
        assert_eq!(a.declaration_blocks[0].declaration_count, 4);
    }

    #[test]
    fn important_distinguishes_block_fingerprint() {
        let a = analytics(
            ".x { color: red; margin: 1px; padding: 2px; top: 3px; }\n\
             .y { color: red !important; margin: 1px; padding: 2px; top: 3px; }\n",
        );
        assert_eq!(a.declaration_blocks.len(), 2);
        assert_ne!(
            a.declaration_blocks[0].fingerprint, a.declaration_blocks[1].fingerprint,
            "!important changes the block fingerprint"
        );
    }

    #[test]
    fn var_referenced_and_token_defined_values_are_not_counted_as_distinct() {
        // Load-bearing for the v3 styling-health sprawl drift sub-term: the
        // distinct-value sets (box_shadows / border_radii / line_heights) count
        // ONLY hardcoded literals. A value referenced via `var(--*)` parses as
        // `Property::Unparsed` in lightningcss, so it never reaches the typed
        // `Property::BoxShadow` / `BorderRadius` / `LineHeight` arms, and a token
        // DEFINITION (`--x: 4px`) is a `Property::Custom`. Both are therefore
        // invisible to the sprawl counts. This is what makes a well-tokenized
        // design system score 0 sprawl regardless of how many tokens it defines;
        // the v3 grade's entire FP-safety rests on this lightningcss behavior, so
        // it is pinned here (a future lightningcss change that typed `var()` values
        // would break tokenized systems silently and must trip this test).
        let tokenized = analytics(
            ":root { --r: 4px; --s: 0 1px 2px #0000001a; --lh: 1.5; }\n\
             .a { border-radius: var(--r); box-shadow: var(--s); line-height: var(--lh); }\n\
             .b { border-radius: var(--r); box-shadow: var(--s); line-height: var(--lh); }\n",
        );
        assert!(
            tokenized.border_radii.is_empty(),
            "var()-referenced radii are not counted: {:?}",
            tokenized.border_radii
        );
        assert!(
            tokenized.box_shadows.is_empty(),
            "var()-referenced shadows are not counted: {:?}",
            tokenized.box_shadows
        );
        assert!(
            tokenized.line_heights.is_empty(),
            "var()-referenced line-heights are not counted: {:?}",
            tokenized.line_heights
        );

        // Control: hardcoded literal values ARE counted, so the sprawl signal is
        // not simply inert. Two distinct hardcoded radii / shadows / line-heights.
        let hardcoded = analytics(
            ".a { border-radius: 4px; box-shadow: 0 1px 2px #0000001a; line-height: 1.4; }\n\
             .b { border-radius: 6px; box-shadow: 0 2px 4px #0000001f; line-height: 1.6; }\n",
        );
        assert_eq!(
            hardcoded.border_radii.len(),
            2,
            "distinct hardcoded radii counted: {:?}",
            hardcoded.border_radii
        );
        assert_eq!(
            hardcoded.box_shadows.len(),
            2,
            "distinct hardcoded shadows counted: {:?}",
            hardcoded.box_shadows
        );
        assert_eq!(
            hardcoded.line_heights.len(),
            2,
            "distinct hardcoded line-heights counted: {:?}",
            hardcoded.line_heights
        );
    }

    #[test]
    fn import_layer_records_named_imports_and_controls() {
        let a = analytics(
            "@layer vendor, vendor.unused, remote, conditional, app, empty, anon_target, unlayered_target;\n\
             @import \"./vendor.css\" layer(vendor.reset);\n\
             @import url(\"./remote.css\") layer(remote);\n\
             @import url(./conditional.css) layer(conditional) supports(display: grid) screen;\n\
             @import \"./anon.css\" layer;\n\
             @import \"./plain.css\";\n\
             @layer app { body { margin: 0; } }\n",
        );

        assert_eq!(
            a.populated_layers,
            vec![
                "app".to_string(),
                "conditional".to_string(),
                "remote".to_string(),
                "vendor.reset".to_string(),
            ]
        );
        assert_eq!(
            a.layer_imports,
            vec![
                CssLayerImport {
                    url: "./vendor.css".to_string(),
                    layer: CssImportLayer::Named("vendor.reset".to_string()),
                },
                CssLayerImport {
                    url: "./remote.css".to_string(),
                    layer: CssImportLayer::Named("remote".to_string()),
                },
                CssLayerImport {
                    url: "./conditional.css".to_string(),
                    layer: CssImportLayer::Named("conditional".to_string()),
                },
                CssLayerImport {
                    url: "./anon.css".to_string(),
                    layer: CssImportLayer::Anonymous,
                },
                CssLayerImport {
                    url: "./plain.css".to_string(),
                    layer: CssImportLayer::Unlayered,
                },
            ]
        );

        // Controls: truly empty layers, sibling sublayers, anonymous `layer`,
        // and unlayered `@import` rules must stay unpopulated.
        for expected_unpopulated in ["empty", "vendor.unused", "anon_target", "unlayered_target"] {
            assert!(
                a.declared_layers.iter().any(|l| l == expected_unpopulated),
                "expected `{expected_unpopulated}` in declared_layers: {:?}",
                a.declared_layers
            );
            assert!(
                !a.populated_layers.iter().any(|l| l == expected_unpopulated),
                "expected `{expected_unpopulated}` to remain unpopulated: {:?}",
                a.populated_layers
            );
        }
    }

    #[test]
    fn escaped_dot_in_layer_ident_stays_distinct_from_sublayer() {
        let a = analytics(
            "@layer vendor.reset, vendor\\.reset;\n\
             @import \"./x.css\" layer(vendor\\.reset);\n",
        );
        assert!(
            a.declared_layers.iter().any(|l| l == "vendor.reset"),
            "sublayer declared: {:?}",
            a.declared_layers
        );
        assert!(
            a.declared_layers.iter().any(|l| l == r"vendor\.reset"),
            "escaped single-segment ident declared: {:?}",
            a.declared_layers
        );
        assert_eq!(a.populated_layers, vec![r"vendor\.reset".to_string()]);
    }

    #[test]
    fn deep_dotted_layer_name_does_not_expand_quadratically() {
        let chain = vec!["a"; 2000].join(".");
        let source = format!("@import \"./v.css\" layer({chain});\n");
        let a = analytics(&source);
        assert_eq!(a.populated_layers.len(), 1);
        assert_eq!(a.populated_layers[0].len(), chain.len());

        // Long parent name repeated across many child layer statements stays
        // bounded by `MAX_LAYER_BYTES`.
        let parent = "p".repeat(16 * 1024);
        let mut children = String::new();
        for i in 0..64 {
            let _ = std::fmt::Write::write_fmt(&mut children, format_args!("@layer c{i};"));
        }
        let nested_source = format!("@layer {parent} {{ {children} }}\n");
        let nested = analytics(&nested_source);
        let total_bytes: usize = nested
            .declared_layers
            .iter()
            .chain(nested.populated_layers.iter())
            .map(String::len)
            .sum();
        assert!(
            total_bytes <= MAX_LAYER_BYTES,
            "layer bytes exceeded cap: {total_bytes} > {MAX_LAYER_BYTES}"
        );
    }

    #[test]
    fn nested_layer_blocks_and_statements_qualify_names() {
        let a = analytics(
            "@layer theme, theme.dark, theme.light, isolated;\n\
             @layer theme {\n\
               @layer dark, unused_sub;\n\
               @layer dark { .btn { color: white; } }\n\
             }\n\
             @layer {\n\
               @layer isolated { .x { color: red; } }\n\
             }\n",
        );

        assert_eq!(
            a.populated_layers,
            vec!["theme".to_string(), "theme.dark".to_string()]
        );

        for expected_unpopulated in ["theme.light", "theme.unused_sub", "isolated"] {
            assert!(
                a.declared_layers.iter().any(|l| l == expected_unpopulated),
                "expected `{expected_unpopulated}` in declared_layers: {:?}",
                a.declared_layers
            );
            assert!(
                !a.populated_layers.iter().any(|l| l == expected_unpopulated),
                "expected `{expected_unpopulated}` to remain unpopulated: {:?}",
                a.populated_layers
            );
        }
    }
}
