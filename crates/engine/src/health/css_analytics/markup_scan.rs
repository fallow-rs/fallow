use super::*;

/// The markup / source-derived CSS candidate lists, gathered in one pass-set so
/// the orchestrator stays a thin assembler.
pub(super) struct MarkupCssCandidates {
    pub(super) tailwind_arbitrary_values: Vec<fallow_output::TailwindArbitraryValue>,
    pub(super) cva_duplicate_variant_blocks: Vec<fallow_output::CvaDuplicateVariantBlock>,
    pub(super) cva_variant_token_drifts: Vec<fallow_output::CvaVariantTokenDrift>,
    pub(super) unresolved_class_references: Vec<fallow_output::UnresolvedClassReference>,
    pub(super) unreferenced_css_classes: Vec<fallow_output::UnreferencedCssClass>,
    pub(super) unused_theme_tokens: Vec<fallow_output::UnusedThemeToken>,
    pub(super) near_duplicate_theme_tokens: Vec<fallow_output::NearDuplicateThemeToken>,
    pub(super) near_duplicate_css_in_js_tokens: Vec<fallow_output::NearDuplicateThemeToken>,
}

struct ThemeTokenCandidates {
    unused: Vec<fallow_output::UnusedThemeToken>,
    near_duplicates: Vec<fallow_output::NearDuplicateThemeToken>,
    css_in_js_near_duplicates: Vec<fallow_output::NearDuplicateThemeToken>,
}

/// Run the markup / source-scanning CSS candidates (Tailwind arbitrary values,
/// likely class typos, unreferenced global classes, unused `@theme` tokens),
/// each honoring the same ignore / changed / workspace filters and setting its
/// own summary counts.
pub(super) struct MarkupCssCandidateInput<'a> {
    pub(super) tokens: &'a CssTokenSets,
    pub(super) files: &'a [fallow_types::discover::DiscoveredFile],
    pub(super) css_in_js_definers: Option<&'a CssInJsDefiners>,
    pub(super) config: &'a ResolvedConfig,
    pub(super) ignore_set: &'a globset::GlobSet,
    pub(super) changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) output_changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) css_deep: bool,
    pub(super) ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    pub(super) styling_artifacts: Option<&'a StylingAnalysisArtifacts>,
    pub(super) token_candidates: &'a StylingTokenCandidateCache<'a>,
    pub(super) summary: &'a mut fallow_output::CssAnalyticsSummary,
}

#[derive(Default)]
struct FusedChunk {
    tailwind_hits: Vec<TailwindFileHits>,
    cva: CvaScanAccum,
    unresolved_refs: Vec<fallow_output::UnresolvedClassReference>,
    seen_unresolved: rustc_hash::FxHashSet<(String, u32, String)>,
    ref_surface: CssReferenceSurfacePartial,
}

struct FusedScanPlan<'a> {
    ctx: HealthScanCtx<'a>,
    output_changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    uses_tailwind: bool,
    typo_targets: Option<&'a TypoTargets<'a>>,
    cva_token_candidates: Option<&'a [ComparableThemeTokenCandidate]>,
    target_filter: Option<&'a CssReferenceTargetFilter<'a>>,
}

fn scan_fused_file(
    chunk: &mut FusedChunk,
    file_idx: usize,
    file: &fallow_types::discover::DiscoveredFile,
    plan: &FusedScanPlan<'_>,
) {
    let markup_rel = if plan.uses_tailwind || plan.typo_targets.is_some() {
        markup_scan_target_rel(file, plan.ctx)
    } else {
        None
    };
    let cva_rel = is_js_style_scan_target(file, plan.ctx);
    let ref_ext = if plan.target_filter.is_some() {
        is_css_reference_surface_source_target(file, plan.ctx.config, plan.ctx.ignore_set)
    } else {
        None
    };
    if markup_rel.is_none() && cva_rel.is_none() && ref_ext.is_none() {
        return;
    }
    let Ok(source) = std::fs::read_to_string(&file.path) else {
        return;
    };

    let mut pre_scanned_markup: Option<fallow_extract::css_classes::MarkupClassScan> = None;
    if let Some(ref rel) = markup_rel {
        if plan.uses_tailwind {
            let uses = scan_tailwind_arbitrary_values(&source, plan.ctx.config);
            if !uses.is_empty() {
                let reported = plan.output_changed_files.is_none_or(|changed| {
                    css_output_path_in_changed_scope(rel, plan.ctx.config, changed)
                });
                chunk.tailwind_hits.push(TailwindFileHits {
                    file_idx,
                    rel: rel.clone(),
                    reported,
                    uses,
                });
            }
        }
        if let Some(targets) = plan.typo_targets {
            let scan = fallow_extract::css_classes::scan_markup_class_tokens(&source);
            collect_unresolved_class_refs_from_tokens(
                &scan.static_tokens,
                rel,
                targets,
                &mut chunk.seen_unresolved,
                &mut chunk.unresolved_refs,
            );
            pre_scanned_markup = Some(scan);
        }
    }

    if let Some(ref rel) = cva_rel {
        collect_cva_for_source(
            rel,
            &source,
            plan.cva_token_candidates,
            plan.ctx.config,
            &mut chunk.cva,
        );
    }

    if let Some(ext) = ref_ext {
        chunk.ref_surface.add_source_file(
            file_idx,
            ext,
            &source,
            pre_scanned_markup.as_ref(),
            plan.target_filter,
        );
    }
}

fn merge_fused_chunks(mut a: FusedChunk, b: FusedChunk) -> FusedChunk {
    a.tailwind_hits.extend(b.tailwind_hits);
    for (k, v) in b.cva.blocks {
        a.cva.blocks.entry(k).or_default().extend(v);
    }
    for drift in b.cva.drifts {
        let key = (
            drift.path.clone(),
            drift.line,
            drift.class_token.clone(),
            drift.nearest_token.name.clone(),
        );
        if a.cva.seen_drifts.insert(key) {
            a.cva.drifts.push(drift);
        }
    }
    for uref in b.unresolved_refs {
        let key = (uref.path.clone(), uref.line, uref.class.clone());
        if a.seen_unresolved.insert(key) {
            a.unresolved_refs.push(uref);
        }
    }
    a.ref_surface = a.ref_surface.merge(b.ref_surface);
    a
}

pub(super) fn scan_markup_css_candidates(
    input: &mut MarkupCssCandidateInput<'_>,
) -> MarkupCssCandidates {
    let ctx = markup_scan_ctx(input);
    let fallback_class_inventory;
    let class_inventory = if let Some(artifacts) = input.styling_artifacts {
        &artifacts.class_inventory
    } else {
        fallback_class_inventory = css_class_inventory(input.files, input.config, input.ignore_set);
        &fallback_class_inventory
    };

    input.summary.preprocessor_stylesheets = saturate_len(class_inventory.preprocessor_files);
    let abstain_preprocessor = class_inventory.preprocessor_files > class_inventory.css_files;
    if abstain_preprocessor {
        input.summary.preprocessor_reachability_abstained = true;
    }

    let uses_tailwind = project_uses_tailwind(&input.config.root);
    let typo_targets = (!abstain_preprocessor && !class_inventory.typo_target_classes.is_empty())
        .then(|| {
            build_typo_targets(
                &class_inventory.typo_target_classes,
                class_inventory.loads_tailwind || uses_tailwind,
            )
        });

    let run_unreferenced = ctx.changed_files.is_none()
        && ctx.ws_roots.is_none()
        && !abstain_preprocessor
        && !class_inventory.defined_classes.is_empty();
    let published = run_unreferenced.then(|| published_css_paths(input.config));
    let target_filter = match (&published, input.styling_artifacts) {
        (Some(published), None) => {
            let filter = CssReferenceTargetFilter::from_inventory(class_inventory, published);
            (!filter.is_empty()).then_some(filter)
        }
        _ => None,
    };

    let cva_token_candidates: Option<&[ComparableThemeTokenCandidate]> =
        if input.token_candidates.is_definitely_empty() {
            None
        } else {
            let candidates = input.token_candidates.get();
            (!candidates.is_empty()).then_some(candidates)
        };

    let plan = FusedScanPlan {
        ctx,
        output_changed_files: input.output_changed_files,
        uses_tailwind,
        typo_targets: typo_targets.as_ref(),
        cva_token_candidates,
        target_filter: target_filter.as_ref(),
    };
    let files = input.files;
    let (fused, markdown_partial) = rayon::join(
        || {
            files
                .par_iter()
                .enumerate()
                .fold(FusedChunk::default, |mut chunk, (file_idx, file)| {
                    scan_fused_file(&mut chunk, file_idx, file, &plan);
                    chunk
                })
                .reduce(FusedChunk::default, merge_fused_chunks)
        },
        || {
            target_filter.as_ref().map(|filter| {
                collect_markdown_reference_surface_partial(
                    files.len(),
                    ctx.config,
                    ctx.ignore_set,
                    Some(filter),
                )
            })
        },
    );

    let tailwind_arbitrary_values =
        finalize_tailwind_arbitrary_values(fused.tailwind_hits, input.summary);
    let cva_duplicate_variant_blocks = finalize_cva_duplicate_variant_blocks(fused.cva.blocks);
    let mut cva_variant_token_drifts = fused.cva.drifts;
    sort_cva_variant_token_drifts(&mut cva_variant_token_drifts);

    let mut unresolved_class_references = fused.unresolved_refs;
    sort_unresolved_class_references(&mut unresolved_class_references);
    input.summary.unresolved_class_references = saturate_len(unresolved_class_references.len());

    let unreferenced_css_classes = resolve_unreferenced_css_classes(
        published.as_ref(),
        class_inventory,
        fused.ref_surface,
        markdown_partial,
        input,
    );

    let theme = scan_theme_token_candidates(input);

    MarkupCssCandidates {
        tailwind_arbitrary_values,
        cva_duplicate_variant_blocks,
        cva_variant_token_drifts,
        unresolved_class_references,
        unreferenced_css_classes,
        unused_theme_tokens: theme.unused,
        near_duplicate_theme_tokens: theme.near_duplicates,
        near_duplicate_css_in_js_tokens: theme.css_in_js_near_duplicates,
    }
}

fn resolve_unreferenced_css_classes(
    published: Option<&rustc_hash::FxHashSet<String>>,
    class_inventory: &CssClassInventory,
    ref_surface: CssReferenceSurfacePartial,
    markdown_partial: Option<CssReferenceSurfacePartial>,
    input: &mut MarkupCssCandidateInput<'_>,
) -> Vec<fallow_output::UnreferencedCssClass> {
    let Some(published) = published else {
        return Vec::new();
    };
    let owned_surface;
    let surface = if let Some(artifacts) = input.styling_artifacts {
        &artifacts.reference_surface
    } else if let Some(markdown_partial) = markdown_partial {
        owned_surface = ref_surface.merge(markdown_partial).finish();
        &owned_surface
    } else {
        return Vec::new();
    };
    finalize_unreferenced_css_classes(
        class_inventory,
        published,
        input.config,
        surface,
        input.summary,
    )
}

fn scan_theme_token_candidates(input: &mut MarkupCssCandidateInput<'_>) -> ThemeTokenCandidates {
    let unused_theme_tokens = scan_unused_theme_tokens(&mut UnusedThemeTokenScanInput {
        tokens: input.tokens,
        files: input.files,
        config: input.config,
        ignore_set: input.ignore_set,
        changed_files: input.changed_files,
        output_changed_files: input.output_changed_files,
        ws_roots: input.ws_roots,
        summary: input.summary,
    });
    let near_duplicate_theme_tokens = if input.css_deep {
        scan_near_duplicate_theme_tokens(&mut UnusedThemeTokenScanInput {
            tokens: input.tokens,
            files: input.files,
            config: input.config,
            ignore_set: input.ignore_set,
            changed_files: input.changed_files,
            output_changed_files: input.output_changed_files,
            ws_roots: input.ws_roots,
            summary: input.summary,
        })
    } else {
        Vec::new()
    };
    let near_duplicate_css_in_js_tokens = if input.css_deep {
        scan_near_duplicate_css_in_js_tokens(&mut NearDuplicateCssInJsTokenScanInput {
            config: input.config,
            changed_files: input.changed_files,
            output_changed_files: input.output_changed_files,
            ws_roots: input.ws_roots,
            summary: input.summary,
            css_in_js_definers: input.css_in_js_definers,
        })
    } else {
        Vec::new()
    };

    ThemeTokenCandidates {
        unused: unused_theme_tokens,
        near_duplicates: near_duplicate_theme_tokens,
        css_in_js_near_duplicates: near_duplicate_css_in_js_tokens,
    }
}

fn markup_scan_ctx<'a>(input: &MarkupCssCandidateInput<'a>) -> HealthScanCtx<'a> {
    HealthScanCtx {
        config: input.config,
        ignore_set: input.ignore_set,
        changed_files: input.changed_files,
        output_changed_files: None,
        ws_roots: input.ws_roots,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CssScanKind {
    Css,
    Preprocessor,
    Sfc,
    CssInJs,
}

pub(super) fn css_report_scan_target<'a>(
    file: &'a fallow_types::discover::DiscoveredFile,
    ctx: HealthScanCtx<'_>,
) -> Option<(&'a std::path::Path, CssScanKind)> {
    let HealthScanCtx {
        config,
        ignore_set,
        changed_files,
        output_changed_files: _,
        ws_roots,
    } = ctx;

    let path = &file.path;
    let extension = path.extension().and_then(|ext| ext.to_str());
    let kind = match extension {
        Some("css") => CssScanKind::Css,
        Some("scss" | "sass" | "less") => CssScanKind::Preprocessor,
        Some("vue" | "svelte") => CssScanKind::Sfc,
        Some("js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts") => CssScanKind::CssInJs,
        _ => return None,
    };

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
    Some((relative, kind))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GradePolicy {
    Structural,
    StructuralNoDedup,
    Atomic,
}

pub(super) struct CssScanItem<'a> {
    pub(super) source: std::borrow::Cow<'a, str>,
    /// Further stylesheets of the same source whose analytics merge into
    /// `source`'s (hoisted Sass parent-suffix rules).
    pub(super) layers: Vec<String>,
    pub(super) policy: GradePolicy,
    pub(super) report_notable: bool,
    /// `true` for the lowered form of a Sass/Less source.
    pub(super) from_preprocessor: bool,
}

impl<'a> CssScanItem<'a> {
    fn new(source: std::borrow::Cow<'a, str>, policy: GradePolicy, report_notable: bool) -> Self {
        Self {
            source,
            layers: Vec::new(),
            policy,
            report_notable,
            from_preprocessor: false,
        }
    }
}

pub(super) fn css_report_scan_items<'a>(
    source: &'a str,
    path: &std::path::Path,
    kind: CssScanKind,
) -> Vec<CssScanItem<'a>> {
    use std::borrow::Cow;
    match kind {
        CssScanKind::Css => vec![CssScanItem::new(
            Cow::Borrowed(source),
            GradePolicy::Structural,
            true,
        )],
        CssScanKind::Preprocessor => preprocessor_scan_item(source).into_iter().collect(),
        CssScanKind::Sfc => sfc_css_scan_items(source),
        CssScanKind::CssInJs => css_in_js_scan_items(source, path),
    }
}

/// The Sass/Less source of a preprocessor stylesheet or of the
/// `<style lang="scss|sass|less">` blocks of an SFC.
pub(super) fn preprocessor_source_of(
    source: &str,
    kind: CssScanKind,
) -> Option<std::borrow::Cow<'_, str>> {
    match kind {
        CssScanKind::Preprocessor => Some(std::borrow::Cow::Borrowed(source)),
        CssScanKind::Sfc => fallow_extract::sfc_css::sfc_preprocessor_virtual_stylesheet(source)
            .map(std::borrow::Cow::Owned),
        CssScanKind::Css | CssScanKind::CssInJs => None,
    }
}

fn preprocessor_scan_item(source: &str) -> Option<CssScanItem<'static>> {
    let mut layers = preprocessor_virtual_stylesheets(source).into_iter();
    let main = layers.next()?;
    let mut item = CssScanItem::new(std::borrow::Cow::Owned(main), GradePolicy::Structural, true);
    item.layers = layers.collect();
    item.from_preprocessor = true;
    Some(item)
}

fn sfc_css_scan_items(source: &str) -> Vec<CssScanItem<'_>> {
    use std::borrow::Cow;

    let mut items = Vec::new();
    if let Some(virtual_css) = fallow_extract::sfc_css::sfc_virtual_stylesheet(source) {
        items.push(CssScanItem::new(
            Cow::Owned(virtual_css),
            GradePolicy::Structural,
            true,
        ));
    }
    if let Some(preprocessor_source) =
        fallow_extract::sfc_css::sfc_preprocessor_virtual_stylesheet(source)
        && let Some(item) = preprocessor_scan_item(&preprocessor_source)
    {
        items.push(item);
    }
    items
}

fn css_in_js_scan_items<'a>(source: &'a str, path: &std::path::Path) -> Vec<CssScanItem<'a>> {
    use std::borrow::Cow;

    if !source_may_import_css_in_js(source) {
        return Vec::new();
    }
    let mut items = Vec::new();
    if let Some(virtual_css) = fallow_extract::css_in_js_virtual_stylesheet(source) {
        items.push(CssScanItem::new(
            Cow::Owned(virtual_css),
            GradePolicy::Structural,
            true,
        ));
    }
    let sheets = fallow_extract::css_in_js_object_sheets(source, path);
    if let Some(structural) = sheets.structural {
        items.push(CssScanItem::new(
            Cow::Owned(structural),
            GradePolicy::Structural,
            false,
        ));
    }
    if let Some(partial) = sheets.structural_partial {
        items.push(CssScanItem::new(
            Cow::Owned(partial),
            GradePolicy::StructuralNoDedup,
            false,
        ));
    }
    if let Some(atomic) = sheets.atomic {
        items.push(CssScanItem::new(
            Cow::Owned(atomic),
            GradePolicy::Atomic,
            false,
        ));
    }
    items
}

fn source_may_import_css_in_js(source: &str) -> bool {
    const MARKERS: &[&str] = &[
        "styled-components",
        "@emotion/styled",
        "@emotion/react",
        "@emotion/css",
        "@linaria/core",
        "@linaria/react",
        "@vanilla-extract/css",
        "@vanilla-extract/recipes",
        "@pandacss/dev",
        "@stylexjs/stylex",
        "styled-system",
    ];
    MARKERS.iter().any(|marker| source.contains(marker))
        || source.contains("'stylex'")
        || source.contains("\"stylex\"")
}

pub(super) fn is_css_in_js_style_source(specifier: &str) -> bool {
    matches!(
        specifier,
        "styled-components"
            | "@emotion/styled"
            | "@emotion/react"
            | "@emotion/css"
            | "@linaria/core"
            | "@linaria/react"
            | "@vanilla-extract/css"
            | "@vanilla-extract/recipes"
            | "@pandacss/dev"
            | "@stylexjs/stylex"
            | "stylex"
    ) || specifier
        .split(['/', '\\'])
        .any(|segment| segment == "styled-system")
}
