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

/// Run the markup / source-scanning CSS candidates (Tailwind arbitrary values,
/// likely class typos, unreferenced global classes, unused `@theme` tokens),
/// each honoring the same ignore / changed / workspace filters and setting its
/// own summary counts.
pub(super) struct MarkupCssCandidateInput<'a> {
    pub(super) tokens: &'a CssTokenSets,
    pub(super) files: &'a [fallow_types::discover::DiscoveredFile],
    pub(super) css_in_js_definers: Option<&'a CssInJsDefiners>,
    pub(super) config: &'a ResolvedConfig,
    pub(super) workspaces: Option<&'a [fallow_config::WorkspaceInfo]>,
    pub(super) ignore_set: &'a globset::GlobSet,
    pub(super) changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) output_changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) css_deep: bool,
    pub(super) ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    pub(super) styling_artifacts: Option<&'a StylingAnalysisArtifacts>,
    pub(super) walked_class_inventory: Option<&'a CssClassInventory>,
    pub(super) uses_tailwind: bool,
    pub(super) published: &'a std::cell::OnceCell<rustc_hash::FxHashSet<String>>,
    pub(super) unresolved_keyframes: &'a rustc_hash::FxHashSet<&'a str>,
    pub(super) font_face_plan: Option<&'a FontFaceScanPlan>,
    pub(super) theme_plan: Option<&'a ThemeUsageScanPlan>,
    pub(super) token_candidates: &'a StylingTokenCandidateCache<'a>,
    pub(super) summary: &'a mut fallow_output::CssAnalyticsSummary,
    pub(super) delta_mode: MarkupDeltaMode<'a>,
}

pub(super) struct MarkupCssScanOutput {
    pub(super) candidates: MarkupCssCandidates,
    pub(super) referenced_keyframes: rustc_hash::FxHashSet<String>,
    pub(super) theme_utility_located: Vec<(String, std::sync::Arc<str>, u32)>,
    pub(super) captured_fused: Option<CapturedFusedPass>,
}

#[derive(Clone, Default)]
pub(super) struct FusedChunk {
    pub(super) tailwind_hits: Vec<TailwindFileHits>,
    cva: CvaScanAccum,
    unresolved_refs: Vec<fallow_output::UnresolvedClassReference>,
    seen_unresolved: rustc_hash::FxHashSet<(String, u32, String)>,
    ref_surface: CssReferenceSurfacePartial,
    referenced_keyframes: rustc_hash::FxHashSet<String>,
    theme_utility_located: Vec<(String, std::sync::Arc<str>, u32)>,
}

struct FusedScanPlan<'a> {
    ctx: HealthScanCtx<'a>,
    output_changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    uses_tailwind: bool,
    typo_targets: Option<&'a TypoTargets<'a>>,
    cva_token_candidates: Option<&'a [ComparableThemeTokenCandidate]>,
    target_filter: Option<&'a CssReferenceTargetFilter<'a>>,
    unresolved_keyframes: &'a rustc_hash::FxHashSet<&'a str>,
    font_face_plan: Option<&'a FontFaceScanPlan>,
    theme_plan: Option<&'a ThemeUsageScanPlan>,
    source_overrides: Option<&'a rustc_hash::FxHashMap<std::path::PathBuf, String>>,
}

struct FusedFileTargets<'a> {
    markup_rel: Option<String>,
    cva_rel: Option<String>,
    ref_ext: Option<&'a str>,
    scan_keyframes: bool,
    scan_fonts: bool,
    theme_rel: Option<String>,
}

fn classify_fused_file_targets<'a>(
    file: &'a fallow_types::discover::DiscoveredFile,
    plan: &FusedScanPlan<'_>,
) -> Option<FusedFileTargets<'a>> {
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

    let ext = file.path.extension().and_then(|e| e.to_str());
    let want_keyframes = !plan.unresolved_keyframes.is_empty() && is_keyframe_markup_extension(ext);
    let want_fonts = plan
        .font_face_plan
        .is_some_and(|p| !p.is_done() && FontFaceScanPlan::is_target_extension(ext));
    let want_theme = plan
        .theme_plan
        .is_some_and(|p| p.needs_source_scan() && ThemeUsageScanPlan::is_target_extension(ext));

    let (scan_keyframes, scan_fonts, theme_rel) = if want_keyframes || want_fonts || want_theme {
        let relative = file
            .path
            .strip_prefix(&plan.ctx.config.root)
            .unwrap_or(&file.path);
        if plan.ctx.ignore_set.is_match(relative) {
            (false, false, None)
        } else {
            let theme_rel = want_theme.then(|| {
                if plan
                    .theme_plan
                    .is_some_and(ThemeUsageScanPlan::needs_consumer_scan)
                {
                    relative.to_string_lossy().replace('\\', "/")
                } else {
                    String::new()
                }
            });
            (want_keyframes, want_fonts, theme_rel)
        }
    } else {
        (false, false, None)
    };

    if markup_rel.is_none()
        && cva_rel.is_none()
        && ref_ext.is_none()
        && !scan_keyframes
        && !scan_fonts
        && theme_rel.is_none()
    {
        return None;
    }

    Some(FusedFileTargets {
        markup_rel,
        cva_rel,
        ref_ext,
        scan_keyframes,
        scan_fonts,
        theme_rel,
    })
}

fn scan_fused_file(
    chunk: &mut FusedChunk,
    file_idx: usize,
    file: &fallow_types::discover::DiscoveredFile,
    plan: &FusedScanPlan<'_>,
) {
    let Some(targets) = classify_fused_file_targets(file, plan) else {
        return;
    };
    let owned_source;
    let source: &str =
        if let Some(overridden) = plan.source_overrides.and_then(|map| map.get(&file.path)) {
            overridden.as_str()
        } else {
            let Ok(disk) = std::fs::read_to_string(&file.path) else {
                return;
            };
            owned_source = disk;
            owned_source.as_str()
        };

    let mut pre_scanned_markup: Option<fallow_extract::css_classes::MarkupClassScan> = None;
    if let Some(ref rel) = targets.markup_rel {
        if plan.uses_tailwind {
            let uses = scan_tailwind_arbitrary_values(source, plan.ctx.config);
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
        if let Some(typo_targets) = plan.typo_targets {
            let scan = fallow_extract::css_classes::scan_markup_class_tokens(source);
            collect_unresolved_class_refs_from_tokens(
                &scan.static_tokens,
                rel,
                typo_targets,
                &mut chunk.seen_unresolved,
                &mut chunk.unresolved_refs,
            );
            pre_scanned_markup = Some(scan);
        }
    }

    if let Some(ref rel) = targets.cva_rel {
        collect_cva_for_source(
            rel,
            source,
            plan.cva_token_candidates,
            plan.ctx.config,
            &mut chunk.cva,
        );
    }

    if let Some(ext) = targets.ref_ext {
        chunk.ref_surface.add_source_file(
            file_idx,
            ext,
            source,
            pre_scanned_markup.as_ref(),
            plan.target_filter,
        );
    }

    if targets.scan_keyframes {
        scan_source_keyframe_references(
            source,
            plan.unresolved_keyframes,
            &mut chunk.referenced_keyframes,
        );
    }

    if targets.scan_fonts
        && let Some(font_plan) = plan.font_face_plan
    {
        font_plan.scan_source(source);
    }

    if let Some(ref rel) = targets.theme_rel
        && let Some(theme_plan) = plan.theme_plan
    {
        theme_plan.scan_source(source, rel, &mut chunk.theme_utility_located);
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
    a.referenced_keyframes.extend(b.referenced_keyframes);
    a.theme_utility_located.extend(b.theme_utility_located);
    a
}

pub(super) struct CapturedFusedPass {
    pub(super) chunk: FusedChunk,
    pub(super) markdown_partial: Option<CssReferenceSurfacePartial>,
    pub(super) markdown_walk_indices: rustc_hash::FxHashMap<std::path::PathBuf, usize>,
    pub(super) font_found: Vec<bool>,
    pub(super) theme_unused_found: Vec<bool>,
}

pub(super) struct MarkupReplayFast<'a> {
    pub(super) unchanged_chunk: FusedChunk,
    pub(super) unchanged_markdown_partial: Option<CssReferenceSurfacePartial>,
    pub(super) markdown_walk_indices: rustc_hash::FxHashMap<std::path::PathBuf, usize>,
    pub(super) changed_files: &'a rustc_hash::FxHashSet<std::path::PathBuf>,
    pub(super) base_sources: &'a rustc_hash::FxHashMap<std::path::PathBuf, String>,
    pub(super) base_markdown_sources: &'a rustc_hash::FxHashMap<std::path::PathBuf, String>,
}

pub(super) enum MarkupDeltaMode<'a> {
    None,
    Capture(&'a rustc_hash::FxHashSet<std::path::PathBuf>),
    ReplayFast(Box<MarkupReplayFast<'a>>),
    ReplayFull {
        changed_files: &'a rustc_hash::FxHashSet<std::path::PathBuf>,
        base_sources: &'a rustc_hash::FxHashMap<std::path::PathBuf, String>,
        base_markdown_sources: &'a rustc_hash::FxHashMap<std::path::PathBuf, String>,
    },
}

fn run_fused_markup_scan(
    files: &[fallow_types::discover::DiscoveredFile],
    plan: &FusedScanPlan<'_>,
    mode: MarkupDeltaMode<'_>,
) -> (
    FusedChunk,
    Option<CssReferenceSurfacePartial>,
    Option<CapturedFusedPass>,
) {
    match mode {
        MarkupDeltaMode::None => run_fused_markup_scan_plain(files, plan),
        MarkupDeltaMode::Capture(changed_files) => {
            run_fused_markup_scan_capture(files, plan, changed_files)
        }
        MarkupDeltaMode::ReplayFast(replay) => {
            let MarkupReplayFast {
                unchanged_chunk,
                unchanged_markdown_partial,
                markdown_walk_indices,
                changed_files,
                base_sources: _,
                base_markdown_sources,
            } = *replay;
            let mut changed_chunk = FusedChunk::default();
            for (file_idx, file) in files.iter().enumerate() {
                if changed_files.contains(&file.path) {
                    scan_fused_file(&mut changed_chunk, file_idx, file, plan);
                }
            }
            let md = unchanged_markdown_partial.map(|unchanged| {
                fold_markdown_source_overrides(
                    unchanged,
                    files.len(),
                    plan.ctx.config,
                    &markdown_walk_indices,
                    base_markdown_sources,
                    plan.target_filter,
                )
            });
            (merge_fused_chunks(unchanged_chunk, changed_chunk), md, None)
        }
        MarkupDeltaMode::ReplayFull {
            changed_files,
            base_sources: _,
            base_markdown_sources,
        } => run_fused_markup_scan_replay_full(files, plan, changed_files, base_markdown_sources),
    }
}

fn run_fused_markup_scan_plain(
    files: &[fallow_types::discover::DiscoveredFile],
    plan: &FusedScanPlan<'_>,
) -> (
    FusedChunk,
    Option<CssReferenceSurfacePartial>,
    Option<CapturedFusedPass>,
) {
    let (chunk, md) = rayon::join(
        || {
            files
                .par_iter()
                .enumerate()
                .fold(FusedChunk::default, |mut chunk, (file_idx, file)| {
                    scan_fused_file(&mut chunk, file_idx, file, plan);
                    chunk
                })
                .reduce(FusedChunk::default, merge_fused_chunks)
        },
        || {
            plan.target_filter.map(|filter| {
                collect_markdown_reference_surface_partial(
                    files.len(),
                    plan.ctx.config,
                    plan.ctx.ignore_set,
                    Some(filter),
                )
            })
        },
    );
    (chunk, md, None)
}

fn run_fused_markup_scan_capture(
    files: &[fallow_types::discover::DiscoveredFile],
    plan: &FusedScanPlan<'_>,
    changed_files: &rustc_hash::FxHashSet<std::path::PathBuf>,
) -> (
    FusedChunk,
    Option<CssReferenceSurfacePartial>,
    Option<CapturedFusedPass>,
) {
    let (unchanged_chunk, md_split) = rayon::join(
        || {
            files
                .par_iter()
                .enumerate()
                .filter(|(_, file)| !changed_files.contains(&file.path))
                .fold(FusedChunk::default, |mut chunk, (file_idx, file)| {
                    scan_fused_file(&mut chunk, file_idx, file, plan);
                    chunk
                })
                .reduce(FusedChunk::default, merge_fused_chunks)
        },
        || {
            plan.target_filter.map(|filter| {
                collect_markdown_reference_surface_partial_split(
                    files.len(),
                    plan.ctx.config,
                    plan.ctx.ignore_set,
                    Some(filter),
                    Some(changed_files),
                )
            })
        },
    );
    let mut base_chunk = unchanged_chunk.clone();
    for hit in &mut base_chunk.tailwind_hits {
        hit.reported = true;
    }
    base_chunk.theme_utility_located.clear();
    let (unchanged_md, merged_md, markdown_walk_indices) = match md_split {
        Some((unchanged, changed, walk_indices)) => (
            Some(unchanged.clone()),
            Some(unchanged.merge(changed)),
            walk_indices,
        ),
        None => (None, None, rustc_hash::FxHashMap::default()),
    };
    let captured = CapturedFusedPass {
        chunk: base_chunk,
        markdown_partial: unchanged_md,
        markdown_walk_indices,
        font_found: plan
            .font_face_plan
            .map_or_else(Vec::new, FontFaceScanPlan::snapshot_found),
        theme_unused_found: plan
            .theme_plan
            .map_or_else(Vec::new, ThemeUsageScanPlan::snapshot_unused_found),
    };
    let mut changed_chunk = FusedChunk::default();
    for (file_idx, file) in files.iter().enumerate() {
        if changed_files.contains(&file.path) {
            scan_fused_file(&mut changed_chunk, file_idx, file, plan);
        }
    }
    (
        merge_fused_chunks(unchanged_chunk, changed_chunk),
        merged_md,
        Some(captured),
    )
}

fn run_fused_markup_scan_replay_full(
    files: &[fallow_types::discover::DiscoveredFile],
    plan: &FusedScanPlan<'_>,
    changed_files: &rustc_hash::FxHashSet<std::path::PathBuf>,
    base_markdown_sources: &rustc_hash::FxHashMap<std::path::PathBuf, String>,
) -> (
    FusedChunk,
    Option<CssReferenceSurfacePartial>,
    Option<CapturedFusedPass>,
) {
    let (chunk, md) = rayon::join(
        || {
            files
                .par_iter()
                .enumerate()
                .fold(FusedChunk::default, |mut chunk, (file_idx, file)| {
                    scan_fused_file(&mut chunk, file_idx, file, plan);
                    chunk
                })
                .reduce(FusedChunk::default, merge_fused_chunks)
        },
        || {
            plan.target_filter.map(|filter| {
                let (unchanged, _, split_walk_indices) =
                    collect_markdown_reference_surface_partial_split(
                        files.len(),
                        plan.ctx.config,
                        plan.ctx.ignore_set,
                        Some(filter),
                        Some(changed_files),
                    );
                fold_markdown_source_overrides(
                    unchanged,
                    files.len(),
                    plan.ctx.config,
                    &split_walk_indices,
                    base_markdown_sources,
                    Some(filter),
                )
            })
        },
    );
    (chunk, md, None)
}

pub(super) fn scan_markup_css_candidates(
    input: &mut MarkupCssCandidateInput<'_>,
) -> MarkupCssScanOutput {
    let ctx = markup_scan_ctx(input);
    let fallback_class_inventory;
    let class_inventory = if let Some(artifacts) = input.styling_artifacts {
        &artifacts.class_inventory
    } else if let Some(walked) = input.walked_class_inventory {
        walked
    } else {
        fallback_class_inventory = css_class_inventory(input.files, input.config, input.ignore_set);
        &fallback_class_inventory
    };

    input.summary.preprocessor_stylesheets = saturate_len(class_inventory.preprocessor_files);
    let abstain_preprocessor = class_inventory.preprocessor_files > class_inventory.css_files;
    if abstain_preprocessor {
        input.summary.preprocessor_reachability_abstained = true;
    }

    let uses_tailwind = input.uses_tailwind;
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
    let published = run_unreferenced.then(|| {
        input
            .published
            .get_or_init(|| published_css_paths(input.config))
    });
    let target_filter = match (published, input.styling_artifacts) {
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

    let delta_mode = std::mem::replace(&mut input.delta_mode, MarkupDeltaMode::None);
    let source_overrides = match &delta_mode {
        MarkupDeltaMode::ReplayFast(replay) => Some(replay.base_sources),
        MarkupDeltaMode::ReplayFull { base_sources, .. } => Some(*base_sources),
        MarkupDeltaMode::None | MarkupDeltaMode::Capture(_) => None,
    };
    let plan = FusedScanPlan {
        ctx,
        output_changed_files: input.output_changed_files,
        uses_tailwind,
        typo_targets: typo_targets.as_ref(),
        cva_token_candidates,
        target_filter: target_filter.as_ref(),
        unresolved_keyframes: input.unresolved_keyframes,
        font_face_plan: input.font_face_plan,
        theme_plan: input.theme_plan,
        source_overrides,
    };
    let (fused, markdown_partial, captured_fused) =
        run_fused_markup_scan(input.files, &plan, delta_mode);

    let tailwind_arbitrary_values =
        finalize_tailwind_arbitrary_values(fused.tailwind_hits, input.summary);
    let cva_duplicate_variant_blocks = finalize_cva_duplicate_variant_blocks(fused.cva.blocks);
    let mut cva_variant_token_drifts = fused.cva.drifts;
    sort_cva_variant_token_drifts(&mut cva_variant_token_drifts);

    let mut unresolved_class_references = fused.unresolved_refs;
    sort_unresolved_class_references(&mut unresolved_class_references);
    input.summary.unresolved_class_references = saturate_len(unresolved_class_references.len());

    let unreferenced_css_classes = resolve_unreferenced_css_classes(
        published,
        class_inventory,
        fused.ref_surface,
        markdown_partial,
        input,
    );

    let (near_duplicate_theme_tokens, near_duplicate_css_in_js_tokens) =
        scan_near_duplicate_candidates(input);

    MarkupCssScanOutput {
        candidates: MarkupCssCandidates {
            tailwind_arbitrary_values,
            cva_duplicate_variant_blocks,
            cva_variant_token_drifts,
            unresolved_class_references,
            unreferenced_css_classes,
            unused_theme_tokens: Vec::new(),
            near_duplicate_theme_tokens,
            near_duplicate_css_in_js_tokens,
        },
        referenced_keyframes: fused.referenced_keyframes,
        theme_utility_located: fused.theme_utility_located,
        captured_fused,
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
        input.workspaces,
        surface,
        input.summary,
    )
}

fn scan_near_duplicate_candidates(
    input: &mut MarkupCssCandidateInput<'_>,
) -> (
    Vec<fallow_output::NearDuplicateThemeToken>,
    Vec<fallow_output::NearDuplicateThemeToken>,
) {
    if !input.css_deep {
        return (Vec::new(), Vec::new());
    }
    let near_duplicate_theme_tokens =
        scan_near_duplicate_theme_tokens(&mut UnusedThemeTokenScanInput {
            tokens: input.tokens,
            config: input.config,
            changed_files: input.changed_files,
            output_changed_files: input.output_changed_files,
            ws_roots: input.ws_roots,
            summary: input.summary,
        });
    let near_duplicate_css_in_js_tokens =
        scan_near_duplicate_css_in_js_tokens(&mut NearDuplicateCssInJsTokenScanInput {
            config: input.config,
            changed_files: input.changed_files,
            output_changed_files: input.output_changed_files,
            ws_roots: input.ws_roots,
            summary: input.summary,
            css_in_js_definers: input.css_in_js_definers,
        });
    (near_duplicate_theme_tokens, near_duplicate_css_in_js_tokens)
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
    /// Custom properties referenced by `@container` preludes in a preprocessor
    /// source, including blocks whose body only invokes a mixin or whose value
    /// uses Sass interpolation.
    pub(super) container_referenced_custom_properties: Vec<String>,
    /// Exact source-line `@container style(...)` custom property reads from a
    /// preprocessor source, collected before hoisting replays wrappers onto
    /// other lines.
    pub(super) container_style_property_reads: Vec<(String, u32)>,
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
            container_referenced_custom_properties: Vec::new(),
            container_style_property_reads: Vec::new(),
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
    let lowering = lower_preprocessor_stylesheet(source);
    let mut layers = lowering.layers.into_iter();
    let main = match layers.next() {
        Some(main) => main,
        None if !lowering.container_referenced_custom_properties.is_empty() => String::new(),
        None => return None,
    };
    let mut item = CssScanItem::new(std::borrow::Cow::Owned(main), GradePolicy::Structural, true);
    item.layers = layers.collect();
    item.container_referenced_custom_properties = lowering.container_referenced_custom_properties;
    item.container_style_property_reads = lowering.container_style_property_reads;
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
