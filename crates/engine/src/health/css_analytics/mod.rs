//! CSS analytics execution for `fallow health`.

use fallow_config::ResolvedConfig;
use fallow_types::sort_rows;
use rayon::prelude::*;

use super::dependency_classes::DependencyClasses;
use super::package_json::{
    project_uses_tailwind, project_uses_tailwind_plugin, published_css_paths,
};
use super::runtime_filter::relative_to_root;
use super::tailwind_theme;

mod classes;
mod code_literals;
mod cva;
mod delta;
mod keyframe_hints;
mod layers;
mod markup_scan;
mod near_duplicates;
mod preprocessor;
mod reference_surface;
mod tailwind_config;
mod tailwind_directives;
mod tailwind_utilities;
mod theme_tokens;
mod token_consumers;

pub use delta::{AuditCssDeltaSlot, AuditCssDeltaState, HealthDeltaMode};

use classes::*;
use code_literals::*;
use cva::*;
use keyframe_hints::*;
use layers::*;
use markup_scan::*;
use near_duplicates::*;
use preprocessor::*;
use reference_surface::*;
use tailwind_config::*;
use tailwind_directives::*;
use theme_tokens::*;
use token_consumers::*;

/// Scan markup source for Tailwind arbitrary-value utilities, without the
/// values that match `tailwind_ignore_patterns` of the config.
fn scan_tailwind_arbitrary_values(
    source: &str,
    config: &ResolvedConfig,
) -> Vec<fallow_extract::tailwind::TailwindArbitraryUse> {
    fallow_extract::tailwind::scan_tailwind_arbitrary_values(source)
        .into_iter()
        .filter(|usage| {
            !config
                .tailwind_ignore_patterns
                .iter()
                .any(|pattern| pattern.is_match(&usage.value))
        })
        .collect()
}

const MAX_REPORTED_RAW_STYLE_VALUES: usize = 200;

/// The per-run scan filters shared by every CSS and markup health scanner:
/// resolved config, the ignore globset, the optional changed-file set, and
/// the optional workspace roots.
#[derive(Clone, Copy)]
pub(super) struct HealthScanCtx<'a> {
    pub(super) config: &'a ResolvedConfig,
    pub(super) ignore_set: &'a globset::GlobSet,
    pub(super) changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) output_changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
}

/// Session-owned styling inputs that can be reused by health, audit, and future
/// editor surfaces without rebuilding every source reference corpus.
#[derive(Clone, Debug)]
pub struct StylingAnalysisArtifacts {
    reference_surface: CssReferenceSurface,
    class_inventory: CssClassInventory,
    whole_scope_walk: CssWalkAccum,
}

pub(super) fn build_styling_analysis_artifacts(
    files: &[fallow_types::discover::DiscoveredFile],
    modules: &[fallow_types::extract::ModuleInfo],
    config: &ResolvedConfig,
) -> StylingAnalysisArtifacts {
    let ignore_set = super::ignore::build_ignore_set(&config.health.ignore);
    let scan_css_in_js_sources = modules_use_css_in_js(modules);
    let (whole_scope_walk, walked_inventory) = walk_css_files(
        files,
        HealthScanCtx {
            config,
            ignore_set: &ignore_set,
            changed_files: None,
            output_changed_files: None,
            ws_roots: None,
        },
        scan_css_in_js_sources,
        true,
    );
    StylingAnalysisArtifacts {
        reference_surface: css_reference_surface(files, config, &ignore_set),
        class_inventory: walked_inventory.unwrap_or_default(),
        whole_scope_walk,
    }
}

fn modules_use_css_in_js(modules: &[fallow_types::extract::ModuleInfo]) -> bool {
    modules.iter().any(|module| {
        module
            .imports
            .iter()
            .any(|import| !import.is_type_only && is_css_in_js_style_source(&import.source))
    })
}

/// Compute structural CSS analytics, honoring the same ignore / changed-since /
/// workspace filters as the rest of `fallow health`. Standard CSS is parsed for
/// structural metrics; preprocessor sources are only used by candidate checks
/// that can stay conservative without expanding Sass/Less semantics. Only
/// stylesheets with a structurally notable rule are listed individually; the
/// summary aggregates every analyzed stylesheet. Returns `None` when no
/// stylesheet was analyzed.
/// Project-wide CSS token accumulator: distinct design-token values plus the
/// custom-property / `@keyframes` definition and reference sets, with the first
/// stylesheet that defines/references each keyframe name so a candidate can be
/// located. Populated per stylesheet during the discovery walk, then finalized
/// into the summary counts and the two located keyframe candidate lists.
#[derive(Clone, Default, Debug)]
struct CssTokenSets {
    colors: rustc_hash::FxHashSet<String>,
    font_sizes: rustc_hash::FxHashSet<String>,
    z_indexes: rustc_hash::FxHashSet<String>,
    box_shadows: rustc_hash::FxHashSet<String>,
    border_radii: rustc_hash::FxHashSet<String>,
    line_heights: rustc_hash::FxHashSet<String>,
    defined_custom_props: rustc_hash::FxHashSet<String>,
    referenced_custom_props: rustc_hash::FxHashSet<String>,
    defined_keyframes: rustc_hash::FxHashSet<String>,
    referenced_keyframes: rustc_hash::FxHashSet<String>,
    keyframes_definers: rustc_hash::FxHashMap<String, String>,
    /// The first stylesheet that references each `@keyframes` name, with the
    /// line of the referencing rule.
    keyframe_referencers: rustc_hash::FxHashMap<String, (String, u32)>,
    /// `@keyframes` names that a Sass/Less source defines. Only these are
    /// skipped when an animation value that the scan cannot resolve exists.
    /// Sass can name a plain CSS `@keyframes` through a variable too, but
    /// plain CSS `@keyframes` always stay checked, so that one opaque Sass
    /// value cannot hide every dead plain CSS animation.
    preprocessor_keyframes: rustc_hash::FxHashSet<String>,
    /// `true` when a Sass/Less `animation` value or mixin argument holds an
    /// interpolation.
    opaque_keyframe_reference: bool,
    /// Bare identifiers in Sass/Less `animation` values and mixin call
    /// arguments. One counts as a keyframes reference only when a
    /// `@keyframes` block defines it.
    possible_keyframe_names: rustc_hash::FxHashSet<String>,
    /// Free variables in Sass/Less `animation` values.
    animation_variables: rustc_hash::FxHashSet<String>,
    /// Variables in Sass/Less mixin call arguments.
    argument_variables: rustc_hash::FxHashSet<String>,
    /// The literal names that the assignments of each Sass/Less variable give,
    /// or `None` when one assignment holds a variable or an interpolation.
    variable_values: rustc_hash::FxHashMap<String, Option<rustc_hash::FxHashSet<String>>>,
    /// Declaration-block fingerprint -> (declaration count, occurrences as
    /// `(path, line)`), for cross-file duplicate-block detection.
    declaration_blocks: rustc_hash::FxHashMap<u64, (u16, Vec<(String, u32)>)>,
    /// `@property` registrations and per-stylesheet cascade-layer facts for
    /// cross-file unused-at-rule detection.
    registered_custom_props: rustc_hash::FxHashSet<String>,
    property_registrars: rustc_hash::FxHashMap<String, String>,
    layers: LayerGraph,
    /// `@font-face`-declared families + referenced font families for cross-file
    /// dead-web-font detection, with the first declaring file per family.
    defined_font_faces: rustc_hash::FxHashSet<String>,
    referenced_font_families: rustc_hash::FxHashSet<String>,
    font_face_definers: rustc_hash::FxHashMap<String, String>,
    /// Tailwind v4 `@theme` tokens (custom-property name without `--`) -> first
    /// definition, for token reachability and drift candidates.
    theme_token_definers: rustc_hash::FxHashMap<String, ThemeTokenDefinition>,
    /// CSS custom properties with literal values, including non-`@theme`
    /// variables, for raw-style nearest-token suggestions.
    custom_property_definers: rustc_hash::FxHashMap<String, ThemeTokenDefinition>,
    /// Utility tokens referenced in `@apply` bodies across all CSS, so a theme
    /// token whose utility is applied only in plain CSS is credited as used.
    apply_tokens: rustc_hash::FxHashSet<String>,
    /// Custom-property names (without `--`) read via `var()` inside `@theme`
    /// interiors (lightningcss skips the unknown at-rule, so these are tracked
    /// separately and never pollute the shared `referenced_custom_props` set
    /// the `@property` / unreferenced-custom-property candidates diff against).
    theme_var_reads: rustc_hash::FxHashSet<String>,
    /// Located `@theme`-interior `var()` reads: `(name, path, line)` per read.
    theme_var_reads_located: Vec<(String, String, u32)>,
    /// Located regular-CSS `var()` reads: `(name, path, line)` per read.
    css_var_reads_located: Vec<(String, String, u32)>,
    /// Located class-shaped tokens inside `@apply` bodies: `(token, path, line)`.
    apply_uses_located: Vec<(String, String, u32)>,
    /// `true` when a stylesheet has a Tailwind `@plugin`, or an `@config` file
    /// that can read any token. A plugin reads theme tokens via `theme()` /
    /// `addUtilities` invisibly to the markup / CSS / `var()` scan, so the
    /// unused-theme-token candidate hard-abstains (the DI blind spot).
    has_opaque_theme_reader: bool,
    /// The Tailwind `@config` at-rules: the stylesheet and the path.
    tailwind_configs: rustc_hash::FxHashSet<(String, String)>,
    /// Located raw CSS declaration values from authored structural stylesheets.
    /// The project vocabulary reads them from every scanned file.
    raw_style_values: Vec<fallow_output::RawStyleValue>,
    /// The raw values of the reported files, when a deep run reports only the
    /// changed files. The raw values of the other files would use up the
    /// report limit. `None` when the run reports every scanned file.
    reported_raw_style_values: Option<Vec<fallow_output::RawStyleValue>>,
}

#[derive(Clone, Debug)]
struct ThemeTokenDefinition {
    path: String,
    line: u32,
    value: String,
}

impl CssTokenSets {
    /// Group declaration-block fingerprints seen in 2+ rules into located
    /// duplicate-block candidates, set the summary counts, and sort by estimated
    /// savings descending (then first occurrence path).
    fn group_duplicate_blocks(
        &self,
        summary: &mut fallow_output::CssAnalyticsSummary,
    ) -> Vec<fallow_output::CssDuplicateBlock> {
        use fallow_output::{CssBlockOccurrence, CssCandidateAction, CssDuplicateBlock};

        let mut groups: Vec<CssDuplicateBlock> = self
            .declaration_blocks
            .values()
            .filter(|(_, occurrences)| occurrences.len() >= 2)
            .map(|(declaration_count, occurrences)| {
                let occurrence_count = saturate_len(occurrences.len());
                let estimated_savings = occurrence_count
                    .saturating_sub(1)
                    .saturating_mul(u32::from(*declaration_count));
                let mut occ: Vec<CssBlockOccurrence> = occurrences
                    .iter()
                    .map(|(path, line)| CssBlockOccurrence {
                        path: path.clone(),
                        line: *line,
                    })
                    .collect();
                sort_rows(&mut occ, |a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
                CssDuplicateBlock {
                    declaration_count: *declaration_count,
                    occurrence_count,
                    estimated_savings,
                    occurrences: occ,
                    actions: vec![CssCandidateAction::consolidate_block(occurrence_count)],
                }
            })
            .collect();
        // Highest-savings groups first; tie-break on the first occurrence path for
        // deterministic output.
        sort_rows(&mut groups, |a, b| {
            b.estimated_savings
                .cmp(&a.estimated_savings)
                .then_with(|| occurrence_sort_key(a).cmp(&occurrence_sort_key(b)))
        });
        summary.duplicate_declaration_blocks = saturate_len(groups.len());
        summary.duplicate_declarations_total = groups
            .iter()
            .fold(0u32, |acc, g| acc.saturating_add(g.estimated_savings));
        groups
    }

    /// Fold one stylesheet's analytics into the project-wide token sets,
    /// recording the first-defining file (`rel`) per located name.
    fn record(&mut self, analytics: &fallow_types::extract::CssAnalytics, rel: &str) {
        self.record_design_tokens(analytics);
        self.record_custom_properties(analytics, rel);
        self.record_keyframes(analytics, rel);
        self.record_declaration_blocks(analytics, rel);
        self.record_font_faces_and_layers(analytics, rel);
        self.record_raw_style_values(analytics, rel);
    }

    fn record_design_tokens(&mut self, analytics: &fallow_types::extract::CssAnalytics) {
        self.colors.extend(analytics.colors.iter().cloned());
        self.font_sizes.extend(analytics.font_sizes.iter().cloned());
        self.z_indexes.extend(analytics.z_indexes.iter().cloned());
        self.box_shadows
            .extend(analytics.box_shadows.iter().cloned());
        self.border_radii
            .extend(analytics.border_radii.iter().cloned());
        self.line_heights
            .extend(analytics.line_heights.iter().cloned());
    }

    fn record_custom_properties(
        &mut self,
        analytics: &fallow_types::extract::CssAnalytics,
        rel: &str,
    ) {
        self.defined_custom_props
            .extend(analytics.defined_custom_properties.iter().cloned());
        for token in &analytics.custom_property_definitions {
            self.custom_property_definers
                .entry(token.name.clone())
                .or_insert_with(|| ThemeTokenDefinition {
                    path: rel.to_owned(),
                    line: token.line,
                    value: token.value.clone(),
                });
        }
        self.referenced_custom_props
            .extend(analytics.referenced_custom_properties.iter().cloned());
        for name in &analytics.registered_custom_properties {
            self.registered_custom_props.insert(name.clone());
            self.property_registrars
                .entry(name.clone())
                .or_insert_with(|| rel.to_owned());
        }
    }

    fn record_keyframes(&mut self, analytics: &fallow_types::extract::CssAnalytics, rel: &str) {
        for keyframes in &analytics.referenced_keyframes {
            self.referenced_keyframes.insert(keyframes.clone());
            let line = analytics
                .keyframe_reference_lines
                .binary_search_by(|(name, _)| name.as_str().cmp(keyframes))
                .map_or(0, |index| analytics.keyframe_reference_lines[index].1);
            self.keyframe_referencers
                .entry(keyframes.clone())
                .or_insert_with(|| (rel.to_owned(), line));
        }
        for keyframes in &analytics.defined_keyframes {
            self.defined_keyframes.insert(keyframes.clone());
            self.keyframes_definers
                .entry(keyframes.clone())
                .or_insert_with(|| rel.to_owned());
        }
    }

    fn record_keyframe_hints(&mut self, hints: KeyframeHints) {
        self.opaque_keyframe_reference |= hints.opaque_reference;
        self.possible_keyframe_names.extend(hints.possible_names);
        self.animation_variables.extend(hints.animation_variables);
        self.argument_variables.extend(hints.argument_variables);
        for (variable, names) in hints.assignments {
            let entry = self
                .variable_values
                .entry(variable)
                .or_insert_with(|| Some(rustc_hash::FxHashSet::default()));
            match (entry.as_mut(), names) {
                (Some(known), Some(names)) => known.extend(names),
                _ => *entry = None,
            }
        }
    }

    /// The names that the Sass/Less hints can reference, and whether an
    /// animation value holds a reference that the scan cannot resolve.
    fn resolve_keyframe_hints(&self) -> (rustc_hash::FxHashSet<String>, bool) {
        let mut names = self.possible_keyframe_names.clone();
        let mut opaque = self.opaque_keyframe_reference;
        for variable in &self.animation_variables {
            match self.variable_values.get(variable) {
                Some(Some(values)) => names.extend(values.iter().cloned()),
                _ => opaque = true,
            }
        }
        for variable in &self.argument_variables {
            if let Some(Some(values)) = self.variable_values.get(variable) {
                names.extend(values.iter().cloned());
            }
        }
        (names, opaque)
    }

    fn record_declaration_blocks(
        &mut self,
        analytics: &fallow_types::extract::CssAnalytics,
        rel: &str,
    ) {
        for block in &analytics.declaration_blocks {
            self.declaration_blocks
                .entry(block.fingerprint)
                .or_insert_with(|| (block.declaration_count, Vec::new()))
                .1
                .push((rel.to_owned(), block.line));
        }
    }

    fn record_font_faces_and_layers(
        &mut self,
        analytics: &fallow_types::extract::CssAnalytics,
        rel: &str,
    ) {
        for family in &analytics.referenced_font_families {
            self.referenced_font_families.insert(family.clone());
        }
        for family in &analytics.defined_font_faces {
            self.defined_font_faces.insert(family.clone());
            self.font_face_definers
                .entry(family.clone())
                .or_insert_with(|| rel.to_owned());
        }
        self.layers.record(analytics, rel);
    }

    fn record_raw_style_values(
        &mut self,
        analytics: &fallow_types::extract::CssAnalytics,
        rel: &str,
    ) {
        push_raw_style_values(&mut self.raw_style_values, analytics, rel);
    }

    /// Add the raw values of a file that the run reports.
    fn record_reported_raw_style_values(
        &mut self,
        analytics: &fallow_types::extract::CssAnalytics,
        rel: &str,
    ) {
        if let Some(values) = &mut self.reported_raw_style_values {
            push_raw_style_values(values, analytics, rel);
        }
    }

    /// Fold one stylesheet's scanned Tailwind v4 `@theme` tokens, `@apply` body
    /// tokens, and `var()` reads into the project-wide sets.
    fn record_stylesheet_tokens(
        &mut self,
        tokens: fallow_extract::css::StylesheetTokens,
        rel: &str,
    ) {
        let scan = tokens.theme;
        for token in scan.tokens {
            self.theme_token_definers
                .entry(token.name)
                .or_insert_with(|| ThemeTokenDefinition {
                    path: rel.to_owned(),
                    line: token.line,
                    value: token.value,
                });
        }
        for (name, line) in scan.theme_var_reads {
            self.theme_var_reads.insert(name.clone());
            self.theme_var_reads_located
                .push((name, rel.to_owned(), line));
        }
        self.apply_tokens.extend(
            tokens
                .apply_tokens_located
                .iter()
                .map(|(token, _line)| token.clone()),
        );
        self.apply_uses_located.extend(
            tokens
                .apply_tokens_located
                .into_iter()
                .map(|(token, line)| (token, rel.to_owned(), line)),
        );
        self.css_var_reads_located.extend(
            tokens
                .css_var_reads_located
                .into_iter()
                .map(|(name, line)| (name, rel.to_owned(), line)),
        );
        self.has_opaque_theme_reader |= tokens.has_plugin_directive;
    }

    fn record_tailwind_directives(&mut self, directives: TailwindDirectives, rel: &str) {
        self.has_opaque_theme_reader |= directives.has_plugin;
        self.tailwind_configs.extend(
            directives
                .configs
                .into_iter()
                .map(|path| (rel.to_owned(), path)),
        );
    }

    /// Credit the theme tokens that the Tailwind `@config` files read.
    fn record_tailwind_configs(&mut self, root: &std::path::Path) {
        for (stylesheet, path) in &self.tailwind_configs {
            let stylesheet = root.join(stylesheet);
            let base = stylesheet.parent().unwrap_or(root);
            match config_theme_reads(root, base, path) {
                ConfigThemeReads::Unknown => self.has_opaque_theme_reader = true,
                ConfigThemeReads::Named(texts) => {
                    for text in texts {
                        self.theme_var_reads
                            .extend(custom_property_names(&text).map(str::to_owned));
                        // A theme prefix changes the name to `--tw-color-brand`.
                        self.apply_tokens.insert(text);
                    }
                }
            }
        }
    }

    /// Group unused CSS at-rule entities: `@property` registrations never read
    /// via `var()`, and cascade layers declared but never populated. Sets the
    /// summary counts and returns the located list sorted by (kind, path, name).
    fn group_unused_at_rules(
        &self,
        layer_inputs: LayerResolutionInputs<'_>,
        summary: &mut fallow_output::CssAnalyticsSummary,
    ) -> Vec<fallow_output::UnusedAtRule> {
        use fallow_output::{CssCandidateAction, UnusedAtRule, UnusedAtRuleKind};

        let mut out: Vec<UnusedAtRule> = Vec::new();
        for name in self
            .registered_custom_props
            .difference(&self.referenced_custom_props)
        {
            out.push(UnusedAtRule {
                kind: UnusedAtRuleKind::PropertyRegistration,
                name: name.clone(),
                path: self
                    .property_registrars
                    .get(name)
                    .cloned()
                    .unwrap_or_default(),
                actions: vec![CssCandidateAction::verify_unused_at_rule(
                    UnusedAtRuleKind::PropertyRegistration,
                    name,
                )],
            });
        }
        summary.unused_property_registrations = saturate_len(out.len());
        let property_count = out.len();
        for (name, path) in self.layers.resolve_unused_layers(layer_inputs) {
            let actions = vec![CssCandidateAction::verify_unused_at_rule(
                UnusedAtRuleKind::Layer,
                &name,
            )];
            out.push(UnusedAtRule {
                kind: UnusedAtRuleKind::Layer,
                name,
                path,
                actions,
            });
        }
        summary.unused_layers = saturate_len(out.len() - property_count);
        sort_rows(&mut out, |a, b| {
            (a.kind as u8, &a.path, &a.name).cmp(&(b.kind as u8, &b.path, &b.name))
        });
        out
    }

    /// Fill the summary token counts and return the two located keyframe
    /// candidate lists: defined-but-unused (`unreferenced`) and used-but-
    /// undefined (`undefined`).
    fn finalize(
        &self,
        referenced_keyframes: &rustc_hash::FxHashSet<String>,
        unchecked_keyframes: &rustc_hash::FxHashSet<String>,
        summary: &mut fallow_output::CssAnalyticsSummary,
    ) -> (
        Vec<fallow_output::UnreferencedKeyframes>,
        Vec<fallow_output::UndefinedKeyframes>,
    ) {
        use fallow_output::{CssCandidateAction, UndefinedKeyframes};

        summary.unique_colors = saturate_len(self.colors.len());
        summary.unique_font_sizes = saturate_len(self.font_sizes.len());
        summary.unique_z_indexes = saturate_len(self.z_indexes.len());
        summary.unique_box_shadows = saturate_len(self.box_shadows.len());
        summary.unique_border_radii = saturate_len(self.border_radii.len());
        summary.unique_line_heights = saturate_len(self.line_heights.len());
        summary.custom_properties_defined = saturate_len(self.defined_custom_props.len());
        summary.custom_properties_unreferenced = saturate_len(
            self.defined_custom_props
                .difference(&self.referenced_custom_props)
                .count(),
        );
        // Count-only (per panel review): a var() referenced but defined in no
        // stylesheet is dominated by JS-set design tokens, so locating these
        // would be net-noise. The count is an architecture signal.
        summary.custom_properties_undefined = saturate_len(
            self.referenced_custom_props
                .difference(&self.defined_custom_props)
                .count(),
        );
        summary.keyframes_defined = saturate_len(self.defined_keyframes.len());
        summary.keyframes_unchecked = saturate_len(unchecked_keyframes.len());
        let covered_keyframes: rustc_hash::FxHashSet<String> = referenced_keyframes
            .union(unchecked_keyframes)
            .cloned()
            .collect();
        summary.keyframes_unreferenced = saturate_len(
            self.defined_keyframes
                .difference(&covered_keyframes)
                .count(),
        );
        summary.keyframes_undefined = saturate_len(
            referenced_keyframes
                .difference(&self.defined_keyframes)
                .count(),
        );

        // @keyframes are low-cardinality, so BOTH directions are located (not
        // just counted): defined-but-unused, and used-but-defined-nowhere.
        let unreferenced_keyframes = self.locate_unreferenced_keyframes(&covered_keyframes);
        let undefined_keyframes = locate_keyframe_diff(
            referenced_keyframes,
            &self.defined_keyframes,
            &self.keyframe_referencers,
        )
        .into_iter()
        .map(|(name, (path, line))| UndefinedKeyframes {
            actions: vec![CssCandidateAction::verify_undefined_keyframe(&name)],
            name,
            path,
            line,
        })
        .collect();
        (unreferenced_keyframes, undefined_keyframes)
    }

    fn locate_unreferenced_keyframes(
        &self,
        covered_keyframes: &rustc_hash::FxHashSet<String>,
    ) -> Vec<fallow_output::UnreferencedKeyframes> {
        use fallow_output::{CssCandidateAction, UnreferencedKeyframes};

        locate_keyframe_diff(
            &self.defined_keyframes,
            covered_keyframes,
            &self.keyframes_definers,
        )
        .into_iter()
        .map(|(name, path)| UnreferencedKeyframes {
            actions: vec![CssCandidateAction::verify_keyframe(&name)],
            name,
            path,
        })
        .collect()
    }

    /// `@font-face`-declared families referenced by no `font-family` anywhere in
    /// the project: a dead web-font payload. Located at the declaring stylesheet,
    /// set the summary count.
    fn unused_font_faces(
        &self,
        summary: &mut fallow_output::CssAnalyticsSummary,
    ) -> Vec<fallow_output::UnusedFontFace> {
        use fallow_output::{CssCandidateAction, UnusedFontFace};
        // CSS font-family names are case-insensitive (CSS Fonts Level 4 4.2.1),
        // unlike `@keyframes` custom-ident names (case-sensitive, via
        // `locate_keyframe_diff`), so match case-insensitively while keeping the
        // declared casing for both display and the verify command.
        let referenced_lower: rustc_hash::FxHashSet<String> = self
            .referenced_font_families
            .iter()
            .map(|family| family.to_ascii_lowercase())
            .collect();
        let mut out: Vec<UnusedFontFace> = self
            .defined_font_faces
            .iter()
            .filter(|family| !referenced_lower.contains(&family.to_ascii_lowercase()))
            .map(|family| UnusedFontFace {
                actions: vec![CssCandidateAction::verify_unused_font_face(family)],
                path: self
                    .font_face_definers
                    .get(family)
                    .cloned()
                    .unwrap_or_default(),
                family: family.clone(),
            })
            .collect();
        sort_rows(&mut out, |a, b| {
            (&a.path, &a.family).cmp(&(&b.path, &b.family))
        });
        summary.unused_font_faces = saturate_len(out.len());
        out
    }

    /// Group the distinct `font-size` values by length unit (`px`/`rem`/`em`/`%`/
    /// `pt`/other), set the `font_size_units_used` count, and, when the project
    /// mixes two or more units across enough distinct sizes, return a
    /// consistency candidate (mixing `px` and `rem` for type works against
    /// user-zoom accessibility). Advisory only, never gated.
    fn font_size_unit_mix(
        &self,
        summary: &mut fallow_output::CssAnalyticsSummary,
    ) -> Option<fallow_output::CssNotationConsistency> {
        use fallow_output::{CssCandidateAction, CssNotationConsistency, CssNotationCount};

        let mut counts: rustc_hash::FxHashMap<&'static str, u32> = rustc_hash::FxHashMap::default();
        for value in &self.font_sizes {
            if let Some(unit) = classify_font_size_unit(value) {
                *counts.entry(unit).or_insert(0) += 1;
            }
        }
        summary.font_size_units_used = saturate_len(counts.len());

        // Conservative floor: at least two distinct units AND enough classified
        // sizes that the project plainly has a type scale (so a tiny stylesheet
        // with one px and one rem does not trip it). Smoke-tunable.
        let total: u32 = counts.values().copied().sum();
        if counts.len() < 2 || total < MIN_FONT_SIZE_UNIT_MIX {
            return None;
        }
        let mut notations: Vec<CssNotationCount> = counts
            .into_iter()
            .map(|(notation, count)| CssNotationCount {
                notation: notation.to_owned(),
                count,
            })
            .collect();
        // Dominant unit first; tie-break on the unit name for deterministic output.
        sort_rows(&mut notations, |a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.notation.cmp(&b.notation))
        });
        // Safe: the floor guard above guarantees at least two notations.
        let dominant = notations[0].notation.clone();
        Some(CssNotationConsistency {
            actions: vec![CssCandidateAction::standardize_notation(
                "Font sizes",
                &dominant,
            )],
            axis: "Font sizes".to_owned(),
            notations,
        })
    }
}

/// Fewest distinct unit-classified `font-size` values before a unit-mix candidate
/// is worth surfacing. Below this the project does not yet have a type scale, so
/// a px/rem split is noise rather than an inconsistency.
const MIN_FONT_SIZE_UNIT_MIX: u32 = 6;

/// Classify a `font-size` value's length unit for the unit-consistency
/// candidate. Returns `None` for function values (`clamp()` / `calc()` /
/// `min()` / `max()` / `var()`) and bare keywords (`medium`, `larger`,
/// `inherit`), which carry no single comparable unit. Unit names are lowercased;
/// recognized type units map to a stable label, anything else to `"other"`.
fn classify_font_size_unit(value: &str) -> Option<&'static str> {
    let v = value.trim();
    if v.is_empty() || v.contains('(') {
        return None;
    }
    if let Some(stripped) = v.strip_suffix('%') {
        // A bare `%` font-size is `<number>%`; reject anything else (defensive).
        return stripped
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.')
            .then_some("%");
    }
    let unit_start = v.find(|c: char| c.is_ascii_alphabetic())?;
    let (number, unit) = v.split_at(unit_start);
    // A dimension is `<number><unit>`; a leading non-numeric prefix means a
    // keyword (e.g. `medium`), which has no unit.
    if number.is_empty()
        || !number
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '-' || c == '+')
    {
        return None;
    }
    match unit.to_ascii_lowercase().as_str() {
        "px" => Some("px"),
        "rem" => Some("rem"),
        "em" => Some("em"),
        "pt" => Some("pt"),
        _ => Some("other"),
    }
}

/// Build the sorted `(name, location)` set difference `present - absent`,
/// locating each surviving name via `locator` (the default location when
/// absent). Sorted by `(location, name)` for deterministic output.
fn locate_keyframe_diff<L: Clone + Default + Ord>(
    present: &rustc_hash::FxHashSet<String>,
    absent: &rustc_hash::FxHashSet<String>,
    locator: &rustc_hash::FxHashMap<String, L>,
) -> Vec<(String, L)> {
    let mut out: Vec<(String, L)> = present
        .difference(absent)
        .map(|name| (name.clone(), locator.get(name).cloned().unwrap_or_default()))
        .collect();
    out.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
    out
}

/// Saturating `usize -> u32` for token counts.
/// Add the raw values of one stylesheet to `values`, up to
/// [`MAX_REPORTED_RAW_STYLE_VALUES`].
fn push_raw_style_values(
    values: &mut Vec<fallow_output::RawStyleValue>,
    analytics: &fallow_types::extract::CssAnalytics,
    rel: &str,
) {
    let room = MAX_REPORTED_RAW_STYLE_VALUES.saturating_sub(values.len());
    values.extend(analytics.raw_style_values.iter().take(room).map(|raw| {
        fallow_output::RawStyleValue {
            axis: raw.axis.clone(),
            property: raw.property.clone(),
            value: raw.value.clone(),
            path: rel.to_owned(),
            line: raw.line,
            nearest_token: None,
            actions: vec![fallow_output::CssCandidateAction::replace_raw_style_value(
                &raw.axis, &raw.value,
            )],
        }
    }));
}

fn saturate_len(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

/// `(first path, first line)` sort key for a duplicate block; occurrences are
/// pre-sorted, so the first is the lexicographic minimum.
fn occurrence_sort_key(block: &fallow_output::CssDuplicateBlock) -> (&str, u32) {
    block
        .occurrences
        .first()
        .map_or(("", 0), |occ| (occ.path.as_str(), occ.line))
}

/// Returns the forward-slash relative path for an eligible markup file, or
/// `None` when extension, ignore, changed-files, or workspace filters exclude it.
fn markup_scan_target_rel(
    file: &fallow_types::discover::DiscoveredFile,
    ctx: HealthScanCtx<'_>,
) -> Option<String> {
    let HealthScanCtx {
        config,
        ignore_set,
        changed_files,
        output_changed_files: _,
        ws_roots,
    } = ctx;

    let path = &file.path;
    let extension = path.extension().and_then(|ext| ext.to_str());
    if !extension.is_some_and(is_markup_source_extension) {
        return None;
    }
    let relative = path.strip_prefix(&config.root).unwrap_or(path);
    if ignore_set.is_match(relative) {
        return None;
    }
    if let Some(changed) = changed_files
        && !changed.contains(path)
    {
        return None;
    }
    if let Some(roots) = ws_roots
        && !roots.contains(path)
    {
        return None;
    }
    Some(relative.to_string_lossy().replace('\\', "/"))
}

/// The uses of one Tailwind arbitrary value across the markup files.
struct ArbitraryValueUses {
    count: u32,
    path: String,
    line: u32,
    /// Whether `path` is a file that the report shows.
    reported: bool,
    /// Every file that uses the value.
    use_paths: Vec<String>,
}

#[derive(Clone)]
struct TailwindFileHits {
    file_idx: usize,
    rel: String,
    reported: bool,
    uses: Vec<fallow_extract::tailwind::TailwindArbitraryUse>,
}

fn finalize_tailwind_arbitrary_values(
    mut hits: Vec<TailwindFileHits>,
    summary: &mut fallow_output::CssAnalyticsSummary,
) -> Vec<fallow_output::TailwindArbitraryValue> {
    use fallow_output::TailwindArbitraryValue;

    if hits.is_empty() {
        return Vec::new();
    }
    // Sort by file index so first-occurrence tie-breaking matches file discovery order.
    hits.sort_unstable_by_key(|hit| hit.file_idx);
    let mut agg: rustc_hash::FxHashMap<String, ArbitraryValueUses> =
        rustc_hash::FxHashMap::default();
    let mut total_uses: u32 = 0;
    for TailwindFileHits {
        rel,
        reported,
        uses,
        ..
    } in hits
    {
        for arb in uses {
            total_uses = total_uses.saturating_add(1);
            let entry = agg.entry(arb.value).or_insert_with(|| ArbitraryValueUses {
                count: 0,
                path: rel.clone(),
                line: arb.line,
                reported,
                use_paths: Vec::new(),
            });
            entry.count = entry.count.saturating_add(1);
            if entry.use_paths.last() != Some(&rel) {
                entry.use_paths.push(rel.clone());
            }
            if reported && !entry.reported {
                entry.path.clone_from(&rel);
                entry.line = arb.line;
                entry.reported = true;
            }
        }
    }

    summary.tailwind_arbitrary_values = saturate_len(agg.len());
    summary.tailwind_arbitrary_value_uses = total_uses;
    let mut out: Vec<TailwindArbitraryValue> = agg
        .into_iter()
        .map(|(value, mut uses)| {
            uses.use_paths.sort_unstable();
            uses.use_paths.dedup();
            TailwindArbitraryValue {
                actions: vec![fallow_output::CssCandidateAction::replace_arbitrary_value(
                    &value,
                )],
                value,
                count: uses.count,
                path: uses.path,
                line: uses.line,
                use_paths: uses.use_paths,
            }
        })
        .collect();
    sort_rows(&mut out, |a, b| {
        b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value))
    });
    out
}

fn record_css_analytics_summary(
    summary: &mut fallow_output::CssAnalyticsSummary,
    analytics: &fallow_types::extract::CssAnalytics,
) {
    summary.total_rules = summary.total_rules.saturating_add(analytics.rule_count);
    summary.total_declarations = summary
        .total_declarations
        .saturating_add(analytics.total_declarations);
    summary.important_declarations = summary
        .important_declarations
        .saturating_add(analytics.important_declarations);
    summary.empty_rules = summary
        .empty_rules
        .saturating_add(analytics.empty_rule_count);
    summary.max_nesting_depth = summary.max_nesting_depth.max(analytics.max_nesting_depth);
    if analytics.notable_truncated {
        summary.notable_truncated_files = summary.notable_truncated_files.saturating_add(1);
    }
}

/// The per-file CSS walk accumulator: structural file reports, the project-wide
/// token sets, scoped SFC unused-class findings, and the running summary.
#[derive(Clone, Debug)]
struct CssWalkAccum {
    file_reports: Vec<fallow_output::CssFileAnalytics>,
    summary: fallow_output::CssAnalyticsSummary,
    scoped_unused: Vec<fallow_output::ScopedUnusedClasses>,
    scoped_unused_definitions:
        rustc_hash::FxHashMap<String, Vec<fallow_extract::sfc_css::ScopedUnusedClass>>,
    tokens: CssTokenSets,
    scoring: CssGradeScoring,
}

enum CssReportWalk<'a> {
    Cached(&'a CssWalkAccum),
    Fresh(Box<CssWalkAccum>),
}

impl CssReportWalk<'_> {
    fn as_ref(&self) -> &CssWalkAccum {
        match self {
            Self::Cached(walk) => walk,
            Self::Fresh(walk) => walk,
        }
    }

    fn into_output(
        self,
        summary: fallow_output::CssAnalyticsSummary,
        raw_style_values: Vec<fallow_output::RawStyleValue>,
    ) -> CssReportOutput {
        let (file_reports, scoped_unused, scoped_unused_definitions) = match self {
            Self::Cached(walk) => (
                walk.file_reports.clone(),
                walk.scoped_unused.clone(),
                walk.scoped_unused_definitions.clone(),
            ),
            Self::Fresh(walk) => {
                let CssWalkAccum {
                    file_reports,
                    scoped_unused,
                    scoped_unused_definitions,
                    ..
                } = *walk;
                (file_reports, scoped_unused, scoped_unused_definitions)
            }
        };
        CssReportOutput {
            file_reports,
            summary,
            scoped_unused,
            scoped_unused_definitions,
            raw_style_values,
        }
    }
}

struct CssReportOutput {
    file_reports: Vec<fallow_output::CssFileAnalytics>,
    summary: fallow_output::CssAnalyticsSummary,
    scoped_unused: Vec<fallow_output::ScopedUnusedClasses>,
    scoped_unused_definitions:
        rustc_hash::FxHashMap<String, Vec<fallow_extract::sfc_css::ScopedUnusedClass>>,
    raw_style_values: Vec<fallow_output::RawStyleValue>,
}

#[derive(Clone, Debug, Default)]
struct CssGradeScoring {
    non_atomic_declarations: u32,
    non_atomic_important_declarations: u32,
    non_atomic_max_nesting_depth: u8,
    atomic_declarations: u32,
}

impl CssGradeScoring {
    fn add_non_atomic(&mut self, analytics: &fallow_types::extract::CssAnalytics) {
        self.non_atomic_declarations = self
            .non_atomic_declarations
            .saturating_add(analytics.total_declarations);
        self.non_atomic_important_declarations = self
            .non_atomic_important_declarations
            .saturating_add(analytics.important_declarations);
        self.non_atomic_max_nesting_depth = self
            .non_atomic_max_nesting_depth
            .max(analytics.max_nesting_depth);
    }
}

/// The finalized whole-project token metrics (keyframes, duplicate blocks, unused
/// at-rules, font-size unit mix, unused font faces) derived after the file walk.
struct CssTokenMetrics {
    unreferenced_keyframes: Vec<fallow_output::UnreferencedKeyframes>,
    undefined_keyframes: Vec<fallow_output::UndefinedKeyframes>,
    duplicate_declaration_blocks: Vec<fallow_output::CssDuplicateBlock>,
    unused_at_rules: Vec<fallow_output::UnusedAtRule>,
    font_size_unit_mix: Option<fallow_output::CssNotationConsistency>,
    unused_font_faces: Vec<fallow_output::UnusedFontFace>,
}

/// CSS analytics plus internal-only inputs for the styling-health grade and
/// per-class scoped suppression filtering.
pub(super) struct CssAnalyticsComputation {
    pub(super) report: fallow_output::CssAnalyticsReport,
    pub(super) scoring_inputs: super::styling_score::StylingScoringInputs,
    pub(super) scoped_unused_definitions:
        rustc_hash::FxHashMap<String, Vec<fallow_extract::sfc_css::ScopedUnusedClass>>,
}

struct ParsedCssItem {
    analytics: fallow_types::extract::CssAnalytics,
    stylesheet_tokens: Vec<fallow_extract::css::StylesheetTokens>,
    policy: GradePolicy,
    report_notable: bool,
    from_preprocessor: bool,
}

struct ParsedCssFile {
    rel: String,
    reported: bool,
    scoped_unused: Option<fallow_extract::sfc_css::ScopedUnusedClasses>,
    keyframe_hints: Option<KeyframeHints>,
    tailwind_directives: TailwindDirectives,
    items: Vec<ParsedCssItem>,
    class_inventory: Option<FileClassInventory>,
}

fn parse_css_file(
    file: &fallow_types::discover::DiscoveredFile,
    ctx: HealthScanCtx<'_>,
    scan_css_in_js_sources: bool,
    collect_class_inventory: bool,
    source_overrides: Option<&rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> Option<ParsedCssFile> {
    let css_target = css_report_scan_target(file, ctx)
        .filter(|(_, kind)| *kind != CssScanKind::CssInJs || scan_css_in_js_sources);
    let inv_target = collect_class_inventory
        .then(|| class_inventory_target(file, ctx.config, ctx.ignore_set))
        .flatten();
    if css_target.is_none() && inv_target.is_none() {
        return None;
    }

    let source = source_overrides
        .and_then(|map| map.get(&file.path).cloned())
        .or_else(|| std::fs::read_to_string(&file.path).ok());
    let class_inventory = inv_target.map(|(relative, target)| {
        scan_file_class_inventory_source(relative, target, source.as_deref())
    });

    let (Some((relative, kind)), Some(source)) = (css_target, source) else {
        return class_inventory.map(|inv| ParsedCssFile {
            rel: String::new(),
            reported: false,
            scoped_unused: None,
            keyframe_hints: None,
            tailwind_directives: TailwindDirectives::default(),
            items: Vec::new(),
            class_inventory: Some(inv),
        });
    };

    let scoped_unused = (kind == CssScanKind::Sfc)
        .then(|| fallow_extract::sfc_css::scoped_unused_classes_at(&source))
        .flatten();
    let keyframe_hints =
        preprocessor_source_of(&source, kind).map(|src| preprocessor_keyframe_hints(&src));
    let rel = relative.to_string_lossy().replace('\\', "/");
    let reported = ctx
        .output_changed_files
        .is_none_or(|changed| css_output_path_in_changed_scope(&rel, ctx.config, changed));
    let mut items = Vec::new();
    for item in css_report_scan_items(&source, &file.path, kind) {
        let Some(mut analytics) = fallow_extract::css_metrics::compute_css_analytics(&item.source)
        else {
            continue;
        };
        let mut stylesheet_tokens = vec![fallow_extract::css::scan_stylesheet_tokens(&item.source)];
        for layer in item.layers {
            if let Some(layer_analytics) =
                fallow_extract::css_metrics::compute_css_analytics(&layer)
            {
                merge_css_analytics(&mut analytics, layer_analytics);
            }
            stylesheet_tokens.push(fallow_extract::css::scan_stylesheet_tokens(&layer));
        }
        items.push(ParsedCssItem {
            analytics,
            stylesheet_tokens,
            policy: item.policy,
            report_notable: item.report_notable,
            from_preprocessor: item.from_preprocessor,
        });
    }
    Some(ParsedCssFile {
        rel,
        reported,
        scoped_unused,
        keyframe_hints,
        tailwind_directives: TailwindDirectives::of_file(&source, kind),
        items,
        class_inventory,
    })
}

fn fold_parsed_css_file(parsed: ParsedCssFile, accum: &mut CssWalkAccum) {
    if let Some(found) = parsed.scoped_unused {
        let classes = found.classes;
        accum.summary.scoped_unused_classes = accum
            .summary
            .scoped_unused_classes
            .saturating_add(u32::try_from(classes.len()).unwrap_or(u32::MAX));
        accum
            .scoped_unused
            .push(fallow_output::ScopedUnusedClasses {
                path: parsed.rel.clone(),
                line: found.line,
                classes,
                actions: vec![fallow_output::CssCandidateAction::verify_scoped_classes()],
            });
        accum
            .scoped_unused_definitions
            .insert(parsed.rel.clone(), found.definitions);
    }
    if let Some(hints) = parsed.keyframe_hints {
        accum.tokens.record_keyframe_hints(hints);
    }
    accum
        .tokens
        .record_tailwind_directives(parsed.tailwind_directives, &parsed.rel);
    let mut file_had_sheet = false;
    for mut item in parsed.items {
        file_had_sheet = true;
        for sheet_tokens in item.stylesheet_tokens {
            accum
                .tokens
                .record_stylesheet_tokens(sheet_tokens, &parsed.rel);
        }
        record_css_analytics_summary(&mut accum.summary, &item.analytics);
        if item.from_preprocessor {
            accum
                .tokens
                .preprocessor_keyframes
                .extend(item.analytics.defined_keyframes.iter().cloned());
        }
        match item.policy {
            GradePolicy::Atomic => {
                item.analytics.declaration_blocks.clear();
                item.analytics.raw_style_values.clear();
                accum.tokens.record(&item.analytics, &parsed.rel);
                accum.scoring.atomic_declarations = accum
                    .scoring
                    .atomic_declarations
                    .saturating_add(item.analytics.total_declarations);
            }
            GradePolicy::Structural | GradePolicy::StructuralNoDedup => {
                if item.policy == GradePolicy::StructuralNoDedup {
                    item.analytics.declaration_blocks.clear();
                }
                accum.tokens.record(&item.analytics, &parsed.rel);
                if parsed.reported {
                    accum
                        .tokens
                        .record_reported_raw_style_values(&item.analytics, &parsed.rel);
                }
                accum.scoring.add_non_atomic(&item.analytics);
                if item.report_notable && !item.analytics.notable_rules.is_empty() {
                    accum.file_reports.push(fallow_output::CssFileAnalytics {
                        path: parsed.rel.clone(),
                        analytics: item.analytics,
                    });
                }
            }
        }
    }
    if file_had_sheet {
        accum.summary.files_analyzed = accum.summary.files_analyzed.saturating_add(1);
    }
}

/// Walk every in-scope stylesheet and SFC in parallel, then fold per-file
/// results in deterministic file order. When `collect_class_inventory` is true,
/// extracts the project-wide class inventory during the same file read.
fn walk_css_files(
    files: &[fallow_types::discover::DiscoveredFile],
    ctx: HealthScanCtx<'_>,
    scan_css_in_js_sources: bool,
    collect_class_inventory: bool,
) -> (CssWalkAccum, Option<CssClassInventory>) {
    walk_css_files_with_overrides(
        files,
        ctx,
        scan_css_in_js_sources,
        collect_class_inventory,
        None,
    )
}

fn walk_css_files_with_overrides(
    files: &[fallow_types::discover::DiscoveredFile],
    ctx: HealthScanCtx<'_>,
    scan_css_in_js_sources: bool,
    collect_class_inventory: bool,
    source_overrides: Option<&rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> (CssWalkAccum, Option<CssClassInventory>) {
    let parsed_files: Vec<ParsedCssFile> = files
        .par_iter()
        .filter_map(|file| {
            parse_css_file(
                file,
                ctx,
                scan_css_in_js_sources,
                collect_class_inventory,
                source_overrides,
            )
        })
        .collect();

    let mut accum = CssWalkAccum {
        file_reports: Vec::new(),
        summary: fallow_output::CssAnalyticsSummary::default(),
        scoped_unused: Vec::new(),
        scoped_unused_definitions: rustc_hash::FxHashMap::default(),
        tokens: CssTokenSets {
            reported_raw_style_values: ctx.output_changed_files.map(|_| Vec::new()),
            ..CssTokenSets::default()
        },
        scoring: CssGradeScoring::default(),
    };
    let mut class_inventory = collect_class_inventory.then(CssClassInventory::default);
    for mut parsed in parsed_files {
        if let (Some(item), Some(inv)) = (parsed.class_inventory.take(), class_inventory.as_mut()) {
            fold_file_class_inventory(item, inv);
        }
        fold_parsed_css_file(parsed, &mut accum);
    }
    accum.tokens.record_tailwind_configs(&ctx.config.root);
    (accum, class_inventory)
}

struct PreparedTokenMetrics {
    referenced_keyframes: rustc_hash::FxHashSet<String>,
    opaque_reference: bool,
    unused_font_faces: Vec<fallow_output::UnusedFontFace>,
}

/// Collect initial keyframe and `@font-face` sets before the fused source scan.
///
/// Preprocessor hints and markup references credit only `@keyframes` names that
/// a stylesheet defines, so a stray `animate-*` utility or mixin argument never
/// produces a false `undefined_keyframes` entry.
fn prepare_css_token_metrics(
    tokens: &CssTokenSets,
    summary: &mut fallow_output::CssAnalyticsSummary,
) -> PreparedTokenMetrics {
    let mut referenced_keyframes = tokens.referenced_keyframes.clone();
    let (preprocessor_names, opaque_reference) = tokens.resolve_keyframe_hints();
    for name in preprocessor_names {
        if tokens.defined_keyframes.contains(&name) {
            referenced_keyframes.insert(name);
        }
    }
    let unused_font_faces = tokens.unused_font_faces(summary);
    PreparedTokenMetrics {
        referenced_keyframes,
        opaque_reference,
        unused_font_faces,
    }
}

/// Credit Tailwind-markup-applied keyframes and source-referenced font faces
/// gathered during the fused pass, then finalize the whole-project token metrics.
fn finalize_css_token_metrics(
    tokens: &CssTokenSets,
    mut prepared: PreparedTokenMetrics,
    markup_keyframes: rustc_hash::FxHashSet<String>,
    referenced_font_families: &rustc_hash::FxHashSet<String>,
    layer_inputs: LayerResolutionInputs<'_>,
    summary: &mut fallow_output::CssAnalyticsSummary,
) -> CssTokenMetrics {
    prepared.referenced_keyframes.extend(markup_keyframes);
    // A Sass/Less animation value that the scan cannot resolve can name any
    // `@keyframes` of a Sass/Less source, so the unreferenced check skips
    // those. A `@keyframes` block in plain CSS stays checked.
    let unchecked_keyframes: rustc_hash::FxHashSet<String> = if prepared.opaque_reference {
        tokens
            .preprocessor_keyframes
            .difference(&prepared.referenced_keyframes)
            .cloned()
            .collect()
    } else {
        rustc_hash::FxHashSet::default()
    };

    let (unreferenced_keyframes, undefined_keyframes) = tokens.finalize(
        &prepared.referenced_keyframes,
        &unchecked_keyframes,
        summary,
    );
    let duplicate_declaration_blocks = tokens.group_duplicate_blocks(summary);
    let unused_at_rules = tokens.group_unused_at_rules(layer_inputs, summary);
    let font_size_unit_mix = tokens.font_size_unit_mix(summary);
    let mut unused_font_faces = prepared.unused_font_faces;
    if !unused_font_faces.is_empty() {
        unused_font_faces.retain(|ff| !referenced_font_families.contains(&ff.family));
        summary.unused_font_faces = saturate_len(unused_font_faces.len());
    }

    CssTokenMetrics {
        unreferenced_keyframes,
        undefined_keyframes,
        duplicate_declaration_blocks,
        unused_at_rules,
        font_size_unit_mix,
        unused_font_faces,
    }
}

#[cfg(test)]
fn compute_css_analytics_report(
    files: &[fallow_types::discover::DiscoveredFile],
    modules: &[fallow_types::extract::ModuleInfo],
    ctx: HealthScanCtx<'_>,
) -> Option<CssAnalyticsComputation> {
    compute_css_analytics_report_with_artifacts(files, modules, ctx, None)
}

fn collect_css_in_js_definers_for_run(
    files: &[fallow_types::discover::DiscoveredFile],
    modules: &[fallow_types::extract::ModuleInfo],
    config: &ResolvedConfig,
    source_overrides: Option<&rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> Option<CssInJsDefiners> {
    let has_css_in_js_definer_source = modules.iter().any(|module| {
        module.imports.iter().any(|import| {
            !import.is_type_only
                && (is_css_in_js_token_lib(&import.source)
                    || is_theme_provider_source(&import.source))
        })
    });
    has_css_in_js_definer_source.then(|| {
        let path_by_id: rustc_hash::FxHashMap<fallow_types::discover::FileId, &std::path::Path> =
            files.iter().map(|f| (f.id, f.path.as_path())).collect();
        collect_css_in_js_definers(modules, &path_by_id, config, source_overrides)
    })
}

fn build_report_token_consumers(
    input: CssInJsTokenConsumersInput<'_>,
    mut consumers: Vec<fallow_output::TokenConsumers>,
) -> Vec<fallow_output::TokenConsumers> {
    consumers.extend(build_css_in_js_token_consumers(input));
    sort_rows(&mut consumers, |a, b| {
        a.token
            .cmp(&b.token)
            .then_with(|| a.definition_path.cmp(&b.definition_path))
    });
    consumers
}

fn build_theme_usage_plan(
    tokens: &CssTokenSets,
    ctx: HealthScanCtx<'_>,
    uses_tailwind: bool,
    published: &std::cell::OnceCell<rustc_hash::FxHashSet<String>>,
) -> Option<ThemeUsageScanPlan> {
    (ctx.changed_files.is_none()
        && ctx.ws_roots.is_none()
        && !tokens.theme_token_definers.is_empty()
        && uses_tailwind
        && !project_uses_tailwind_plugin(tokens.has_opaque_theme_reader, &ctx.config.root))
    .then(|| {
        let published = published.get_or_init(|| published_css_paths(ctx.config));
        ThemeUsageScanPlan::new(tokens, ctx.config, published, ctx.output_changed_files)
    })
}

fn unresolved_keyframe_names<'a>(
    tokens: &'a CssTokenSets,
    referenced_keyframes: &rustc_hash::FxHashSet<String>,
) -> rustc_hash::FxHashSet<&'a str> {
    tokens
        .defined_keyframes
        .iter()
        .filter(|name| !referenced_keyframes.contains(*name))
        .map(String::as_str)
        .collect()
}

fn annotated_raw_style_values(
    tokens: &CssTokenSets,
    styling_token_candidates: &StylingTokenCandidateCache<'_>,
) -> Vec<fallow_output::RawStyleValue> {
    let mut raw_style_values = tokens
        .reported_raw_style_values
        .clone()
        .unwrap_or_else(|| tokens.raw_style_values.clone());
    if !raw_style_values.is_empty() {
        annotate_raw_style_value_nearest_tokens(
            &mut raw_style_values,
            styling_token_candidates.get(),
        );
    }
    raw_style_values
}

pub(super) struct CssAnalyticsReportInput<'a> {
    pub(super) files: &'a [fallow_types::discover::DiscoveredFile],
    pub(super) modules: &'a [fallow_types::extract::ModuleInfo],
    pub(super) ctx: HealthScanCtx<'a>,
    pub(super) css_deep: bool,
    pub(super) workspaces: Option<&'a [fallow_config::WorkspaceInfo]>,
    pub(super) styling_artifacts: Option<&'a StylingAnalysisArtifacts>,
    pub(super) delta_mode: Option<HealthDeltaMode<'a>>,
}

#[cfg(test)]
fn compute_css_analytics_report_with_artifacts(
    files: &[fallow_types::discover::DiscoveredFile],
    modules: &[fallow_types::extract::ModuleInfo],
    ctx: HealthScanCtx<'_>,
    styling_artifacts: Option<&StylingAnalysisArtifacts>,
) -> Option<CssAnalyticsComputation> {
    compute_css_analytics_report_with_delta(CssAnalyticsReportInput {
        files,
        modules,
        ctx,
        css_deep: ctx.output_changed_files.is_some(),
        workspaces: None,
        styling_artifacts,
        delta_mode: None,
    })
}

pub(super) fn compute_css_analytics_report_with_delta(
    input: CssAnalyticsReportInput<'_>,
) -> Option<CssAnalyticsComputation> {
    let ctx = input.ctx;
    let early_overrides = input
        .delta_mode
        .as_ref()
        .and_then(HealthDeltaMode::base_sources);
    let css_in_js_definers =
        collect_css_in_js_definers_for_run(input.files, input.modules, ctx.config, early_overrides);
    let uses_tailwind = project_uses_tailwind(&ctx.config.root);
    let published = std::cell::OnceCell::new();
    let scan_css_in_js_sources = modules_use_css_in_js(input.modules);

    let capture_only = input.css_deep || css_in_js_definers.is_some();
    let scope = delta::DeltaScope::for_scan(ctx, scan_css_in_js_sources, capture_only);
    let mut prepared_delta = delta::prepare_css_delta(input.delta_mode, scope);
    let (walk, walked_class_inventory, replay_pass2) = delta::prepare_css_walk_for_delta(
        input.files,
        ctx,
        input.styling_artifacts,
        scan_css_in_js_sources,
        &mut prepared_delta,
    );
    let walk_ref = walk.as_ref();
    let mut summary = walk_ref.summary.clone();
    let styling_token_candidates =
        StylingTokenCandidateCache::new(&walk_ref.tokens, ctx.config, css_in_js_definers.as_ref());
    let raw_style_values = annotated_raw_style_values(&walk_ref.tokens, &styling_token_candidates);
    let is_replay = prepared_delta.source_overrides.is_some();
    let (prepared_metrics, unresolved_keyframes, font_face_plan, theme_plan) =
        prepare_markup_scan_plans(
            &walk_ref.tokens,
            ctx,
            uses_tailwind,
            &published,
            is_replay,
            &mut summary,
        );
    let markup_delta_mode = delta::build_markup_delta_mode(
        replay_pass2,
        &prepared_delta,
        font_face_plan.as_ref(),
        theme_plan.as_ref(),
    );
    let MarkupCssScanOutput {
        candidates,
        referenced_keyframes: markup_keyframes,
        theme_utility_located,
        captured_fused,
    } = scan_markup_css_candidates(&mut MarkupCssCandidateInput {
        tokens: &walk_ref.tokens,
        files: input.files,
        css_in_js_definers: css_in_js_definers.as_ref(),
        config: ctx.config,
        workspaces: input.workspaces,
        ignore_set: ctx.ignore_set,
        changed_files: ctx.changed_files,
        output_changed_files: ctx.output_changed_files,
        css_deep: input.css_deep,
        ws_roots: ctx.ws_roots,
        styling_artifacts: input.styling_artifacts,
        walked_class_inventory: walked_class_inventory.as_ref(),
        uses_tailwind,
        published: &published,
        unresolved_keyframes: &unresolved_keyframes,
        font_face_plan: font_face_plan.as_ref(),
        theme_plan: theme_plan.as_ref(),
        token_candidates: &styling_token_candidates,
        summary: &mut summary,
        delta_mode: markup_delta_mode,
    });
    if let (Some((_, slot)), Some(captured), Some(inv)) = (
        prepared_delta.capture_slot,
        captured_fused,
        walked_class_inventory,
    ) {
        let empty_definers = css_in_js_definers.is_none();
        delta::store_captured_css_delta(slot, walk_ref, inv, captured, empty_definers);
    }
    finalize_css_analytics_computation(CssAnalyticsFinalizeInput {
        walk,
        summary,
        raw_style_values,
        prepared_metrics,
        markup_keyframes,
        font_face_plan,
        theme_plan,
        theme_utility_located,
        candidates,
        files: input.files,
        modules: input.modules,
        config: ctx.config,
        workspaces: input.workspaces,
        css_in_js_definers: css_in_js_definers.as_ref(),
        output_changed_files: ctx.output_changed_files,
        is_replay,
    })
}

fn prepare_markup_scan_plans<'a>(
    tokens: &'a CssTokenSets,
    ctx: HealthScanCtx<'_>,
    uses_tailwind: bool,
    published: &std::cell::OnceCell<rustc_hash::FxHashSet<String>>,
    is_replay: bool,
    summary: &mut fallow_output::CssAnalyticsSummary,
) -> (
    PreparedTokenMetrics,
    rustc_hash::FxHashSet<&'a str>,
    Option<FontFaceScanPlan>,
    Option<ThemeUsageScanPlan>,
) {
    let prepared_metrics = prepare_css_token_metrics(tokens, summary);
    let unresolved_keyframes =
        unresolved_keyframe_names(tokens, &prepared_metrics.referenced_keyframes);
    let font_face_plan = (!prepared_metrics.unused_font_faces.is_empty())
        .then(|| FontFaceScanPlan::new(&prepared_metrics.unused_font_faces));
    let mut theme_plan = build_theme_usage_plan(tokens, ctx, uses_tailwind, published);
    if is_replay && let Some(plan) = theme_plan.as_mut() {
        plan.clear_consumer_scan();
    }
    (
        prepared_metrics,
        unresolved_keyframes,
        font_face_plan,
        theme_plan,
    )
}

struct CssAnalyticsFinalizeInput<'a> {
    walk: CssReportWalk<'a>,
    summary: fallow_output::CssAnalyticsSummary,
    raw_style_values: Vec<fallow_output::RawStyleValue>,
    prepared_metrics: PreparedTokenMetrics,
    markup_keyframes: rustc_hash::FxHashSet<String>,
    font_face_plan: Option<FontFaceScanPlan>,
    theme_plan: Option<ThemeUsageScanPlan>,
    theme_utility_located: Vec<(String, std::sync::Arc<str>, u32)>,
    candidates: MarkupCssCandidates,
    files: &'a [fallow_types::discover::DiscoveredFile],
    modules: &'a [fallow_types::extract::ModuleInfo],
    config: &'a ResolvedConfig,
    workspaces: Option<&'a [fallow_config::WorkspaceInfo]>,
    css_in_js_definers: Option<&'a CssInJsDefiners>,
    output_changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    is_replay: bool,
}

fn finalize_css_analytics_computation(
    input: CssAnalyticsFinalizeInput<'_>,
) -> Option<CssAnalyticsComputation> {
    let CssAnalyticsFinalizeInput {
        walk,
        mut summary,
        raw_style_values,
        prepared_metrics,
        markup_keyframes,
        font_face_plan,
        theme_plan,
        theme_utility_located,
        mut candidates,
        files,
        modules,
        config,
        workspaces,
        css_in_js_definers,
        output_changed_files,
        is_replay,
    } = input;
    let walk_ref = walk.as_ref();
    let referenced_fonts = font_face_plan
        .map(FontFaceScanPlan::finish)
        .unwrap_or_default();
    let metrics = finalize_css_token_metrics(
        &walk_ref.tokens,
        prepared_metrics,
        markup_keyframes,
        &referenced_fonts,
        LayerResolutionInputs {
            files,
            modules,
            config,
        },
        &mut summary,
    );
    let tailwind_consumers = if let Some(plan) = theme_plan {
        let (unused_theme_tokens, consumers) =
            plan.finish(&walk_ref.tokens, &theme_utility_located, &mut summary);
        candidates.unused_theme_tokens = unused_theme_tokens;
        consumers
    } else {
        Vec::new()
    };
    let token_consumers = if is_replay {
        Vec::new()
    } else {
        build_report_token_consumers(
            CssInJsTokenConsumersInput {
                files,
                modules,
                config,
                workspaces,
                definers: css_in_js_definers,
                output_changed_files,
                source_overrides: None,
            },
            tailwind_consumers,
        )
    };
    let scoring_inputs = css_report_scoring_inputs(walk_ref);
    let mut output = walk.into_output(summary, raw_style_values);
    let scoped_unused_definitions = std::mem::take(&mut output.scoped_unused_definitions);
    let report = assemble_css_report(CssReportAssemblyInput {
        output,
        metrics,
        candidates,
        token_consumers,
        config,
        output_changed_files,
    })?;
    Some(CssAnalyticsComputation {
        report,
        scoring_inputs,
        scoped_unused_definitions,
    })
}

fn css_report_walk_with_overrides<'a>(
    files: &[fallow_types::discover::DiscoveredFile],
    ctx: HealthScanCtx<'_>,
    styling_artifacts: Option<&'a StylingAnalysisArtifacts>,
    scan_css_in_js_sources: bool,
    source_overrides: Option<&rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> (CssReportWalk<'a>, Option<CssClassInventory>) {
    let HealthScanCtx {
        changed_files,
        output_changed_files,
        ws_roots,
        ..
    } = ctx;

    if source_overrides.is_none()
        && let Some(artifacts) = styling_artifacts.filter(|_| {
            changed_files.is_none() && output_changed_files.is_none() && ws_roots.is_none()
        })
    {
        (CssReportWalk::Cached(&artifacts.whole_scope_walk), None)
    } else {
        let collect_inventory = (source_overrides.is_some() || styling_artifacts.is_none())
            && changed_files.is_none()
            && ws_roots.is_none();
        let (accum, inventory) = walk_css_files_with_overrides(
            files,
            ctx,
            scan_css_in_js_sources,
            collect_inventory,
            source_overrides,
        );
        (CssReportWalk::Fresh(Box::new(accum)), inventory)
    }
}

fn css_report_scoring_inputs(walk: &CssWalkAccum) -> super::styling_score::StylingScoringInputs {
    super::styling_score::StylingScoringInputs {
        theme_tokens_defined: saturate_len(walk.tokens.theme_token_definers.len()),
        non_atomic_declarations: walk.scoring.non_atomic_declarations,
        non_atomic_important_declarations: walk.scoring.non_atomic_important_declarations,
        non_atomic_max_nesting_depth: walk.scoring.non_atomic_max_nesting_depth,
        atomic_declarations: walk.scoring.atomic_declarations,
    }
}

fn css_report_token_candidates(
    tokens: &CssTokenSets,
    config: &ResolvedConfig,
    css_in_js_definers: Option<&CssInJsDefiners>,
) -> Vec<ComparableThemeTokenCandidate> {
    let mut candidates = comparable_theme_token_candidates(tokens, config);
    candidates.extend(comparable_custom_property_token_candidates(tokens));
    candidates.extend(comparable_css_in_js_token_candidates(css_in_js_definers));
    candidates.extend(comparable_project_vocabulary_candidates(tokens));
    candidates.sort_by(|a, b| theme_token_sort_key(a).cmp(&theme_token_sort_key(b)));
    candidates
}

struct StylingTokenCandidateCache<'a> {
    candidates: std::cell::OnceCell<Vec<ComparableThemeTokenCandidate>>,
    tokens: &'a CssTokenSets,
    config: &'a ResolvedConfig,
    css_in_js_definers: Option<&'a CssInJsDefiners>,
}

impl<'a> StylingTokenCandidateCache<'a> {
    fn new(
        tokens: &'a CssTokenSets,
        config: &'a ResolvedConfig,
        css_in_js_definers: Option<&'a CssInJsDefiners>,
    ) -> Self {
        Self {
            candidates: std::cell::OnceCell::new(),
            tokens,
            config,
            css_in_js_definers,
        }
    }

    fn get(&self) -> &[ComparableThemeTokenCandidate] {
        self.candidates.get_or_init(|| {
            css_report_token_candidates(self.tokens, self.config, self.css_in_js_definers)
        })
    }

    fn is_definitely_empty(&self) -> bool {
        if let Some(candidates) = self.candidates.get() {
            return candidates.is_empty();
        }
        self.tokens.theme_token_definers.is_empty()
            && self.tokens.custom_property_definers.is_empty()
            && self.tokens.raw_style_values.len() < 2
            && self
                .css_in_js_definers
                .is_none_or(|definers| definers.entries.iter().all(|entry| entry.leaves.is_empty()))
    }
}

/// Assemble the final CSS analytics report from the walk accumulator, finalized
/// token metrics, and markup candidates; returns `None` when nothing notable was
/// found (no analyzed files and every candidate list empty).
struct CssReportAssemblyInput<'a> {
    output: CssReportOutput,
    metrics: CssTokenMetrics,
    candidates: MarkupCssCandidates,
    token_consumers: Vec<fallow_output::TokenConsumers>,
    config: &'a ResolvedConfig,
    output_changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
}

fn assemble_css_report(
    input: CssReportAssemblyInput<'_>,
) -> Option<fallow_output::CssAnalyticsReport> {
    use fallow_output::CssAnalyticsReport;

    let CssReportAssemblyInput {
        mut output,
        mut metrics,
        mut candidates,
        mut token_consumers,
        config,
        output_changed_files,
    } = input;

    if let Some(changed) = output_changed_files {
        retain_css_report_changed_scope(CssReportChangedScopeInput {
            output: &mut output,
            metrics: &mut metrics,
            candidates: &mut candidates,
            token_consumers: &mut token_consumers,
            config,
            changed,
        });
    }

    if css_report_is_empty(&output, &metrics, &candidates, &token_consumers) {
        return None;
    }
    let mut scoped_unused = output.scoped_unused;
    sort_rows(&mut scoped_unused, |a, b| a.path.cmp(&b.path));
    sort_raw_style_values(&mut output.raw_style_values);
    output.summary.raw_style_values = saturate_len(output.raw_style_values.len());
    Some(CssAnalyticsReport {
        files: output.file_reports,
        summary: output.summary,
        scoped_unused,
        unreferenced_keyframes: metrics.unreferenced_keyframes,
        undefined_keyframes: metrics.undefined_keyframes,
        duplicate_declaration_blocks: metrics.duplicate_declaration_blocks,
        cva_duplicate_variant_blocks: candidates.cva_duplicate_variant_blocks,
        cva_variant_token_drifts: candidates.cva_variant_token_drifts,
        tailwind_arbitrary_values: candidates.tailwind_arbitrary_values,
        raw_style_values: output.raw_style_values,
        unused_at_rules: metrics.unused_at_rules,
        unresolved_class_references: candidates.unresolved_class_references,
        unreferenced_css_classes: candidates.unreferenced_css_classes,
        unused_font_faces: metrics.unused_font_faces,
        unused_theme_tokens: candidates.unused_theme_tokens,
        near_duplicate_theme_tokens: candidates.near_duplicate_theme_tokens,
        near_duplicate_css_in_js_tokens: candidates.near_duplicate_css_in_js_tokens,
        token_consumers,
        font_size_unit_mix: metrics.font_size_unit_mix,
    })
}

fn css_report_is_empty(
    output: &CssReportOutput,
    metrics: &CssTokenMetrics,
    candidates: &MarkupCssCandidates,
    token_consumers: &[fallow_output::TokenConsumers],
) -> bool {
    output.summary.files_analyzed == 0
        && output.scoped_unused.is_empty()
        && candidates.tailwind_arbitrary_values.is_empty()
        && candidates.cva_duplicate_variant_blocks.is_empty()
        && candidates.cva_variant_token_drifts.is_empty()
        && candidates.unresolved_class_references.is_empty()
        && candidates.unreferenced_css_classes.is_empty()
        && metrics.unused_font_faces.is_empty()
        && candidates.unused_theme_tokens.is_empty()
        && candidates.near_duplicate_theme_tokens.is_empty()
        && candidates.near_duplicate_css_in_js_tokens.is_empty()
        && token_consumers.is_empty()
}

fn sort_raw_style_values(values: &mut [fallow_output::RawStyleValue]) {
    sort_rows(values, |a, b| {
        (&a.path, a.line, &a.axis, &a.property, &a.value).cmp(&(
            &b.path,
            b.line,
            &b.axis,
            &b.property,
            &b.value,
        ))
    });
}

struct CssReportChangedScopeInput<'a> {
    output: &'a mut CssReportOutput,
    metrics: &'a mut CssTokenMetrics,
    candidates: &'a mut MarkupCssCandidates,
    token_consumers: &'a mut Vec<fallow_output::TokenConsumers>,
    config: &'a ResolvedConfig,
    changed: &'a rustc_hash::FxHashSet<std::path::PathBuf>,
}

fn retain_css_report_changed_scope(input: CssReportChangedScopeInput<'_>) {
    let CssReportChangedScopeInput {
        output,
        metrics,
        candidates,
        token_consumers,
        config,
        changed,
    } = input;
    let in_scope = |path: &str| css_output_path_in_changed_scope(path, config, changed);
    output.file_reports.retain(|file| in_scope(&file.path));
    output.scoped_unused.retain(|item| in_scope(&item.path));
    retain_css_metrics_changed_scope(metrics, &in_scope);
    retain_markup_candidates_changed_scope(candidates, &in_scope);
    output.raw_style_values.retain(|item| in_scope(&item.path));
    token_consumers.retain(|item| in_scope(&item.definition_path));
}

fn retain_css_metrics_changed_scope(
    metrics: &mut CssTokenMetrics,
    in_scope: &impl Fn(&str) -> bool,
) {
    metrics
        .unreferenced_keyframes
        .retain(|item| in_scope(&item.path));
    metrics
        .undefined_keyframes
        .retain(|item| in_scope(&item.path));
    metrics.duplicate_declaration_blocks.retain_mut(|block| {
        let has_scoped_occurrence = block.occurrences.iter().any(|item| in_scope(&item.path));
        if has_scoped_occurrence {
            sort_rows(&mut block.occurrences, |a, b| {
                let a_out_of_scope = !in_scope(&a.path);
                let b_out_of_scope = !in_scope(&b.path);
                a_out_of_scope
                    .cmp(&b_out_of_scope)
                    .then_with(|| a.path.cmp(&b.path))
                    .then_with(|| a.line.cmp(&b.line))
            });
        }
        has_scoped_occurrence
    });
    metrics.unused_at_rules.retain(|item| in_scope(&item.path));
    metrics
        .unused_font_faces
        .retain(|item| in_scope(&item.path));
}

fn retain_markup_candidates_changed_scope(
    candidates: &mut MarkupCssCandidates,
    in_scope: &impl Fn(&str) -> bool,
) {
    candidates
        .tailwind_arbitrary_values
        .retain(|item| in_scope(&item.path));
    candidates
        .cva_duplicate_variant_blocks
        .retain(|item| item.occurrences.iter().any(|occ| in_scope(&occ.path)));
    candidates
        .cva_variant_token_drifts
        .retain(|item| in_scope(&item.path));
    candidates
        .unresolved_class_references
        .retain(|item| in_scope(&item.path));
    candidates
        .unreferenced_css_classes
        .retain(|item| in_scope(&item.path));
    candidates
        .unused_theme_tokens
        .retain(|item| in_scope(&item.path));
    candidates
        .near_duplicate_theme_tokens
        .retain(|item| in_scope(&item.path));
    candidates
        .near_duplicate_css_in_js_tokens
        .retain(|item| in_scope(&item.path));
}

fn css_output_path_in_changed_scope(
    path: &str,
    config: &ResolvedConfig,
    changed: &rustc_hash::FxHashSet<std::path::PathBuf>,
) -> bool {
    let relative = std::path::Path::new(path);
    let absolute = config.root.join(relative);
    changed.contains(relative) || changed.contains(&absolute)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap to keep token-consumer assertions concise"
)]
mod token_consumer_tests;

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap to keep changed-scope assertions concise"
)]
mod changed_scope_tests;
