//! In-memory CSS analytics delta capture and replay for `fallow audit`.

use std::path::PathBuf;
use std::sync::Mutex;

use rustc_hash::{FxHashMap, FxHashSet};

use super::CssWalkAccum;
use super::classes::CssClassInventory;
use super::markup_scan::FusedChunk;
use super::reference_surface::CssReferenceSurfacePartial;

/// Slot capturing HEAD's reusable CSS analytics state for an in-memory base
/// delta pass.
pub type AuditCssDeltaSlot = Mutex<Option<Box<AuditCssDeltaState>>>;

/// Controls whether a health run captures reusable CSS state for an in-memory
/// base pass or replays a base pass from in-memory source overrides.
pub enum HealthDeltaMode<'a> {
    /// Capture Pass 1 and unchanged Pass 2 CSS state during the HEAD run.
    Capture {
        /// Changed file paths to partition out of the unchanged Pass 2 state.
        changed_files: &'a FxHashSet<PathBuf>,
        /// Destination slot receiving the captured state.
        slot: &'a AuditCssDeltaSlot,
    },
    /// Replay the base health pass in memory without clearing HEAD's
    /// process-wide health-stage diagnostics on `config.root`.
    Replay {
        /// Captured unchanged CSS state from HEAD, when available.
        css_delta: Option<Box<AuditCssDeltaState>>,
        /// Changed file paths partitioned out during HEAD capture and excluded
        /// from disk markdown reads during full replay.
        changed_files: &'a FxHashSet<PathBuf>,
        /// In-memory base source text of modified source files.
        base_sources: &'a FxHashMap<PathBuf, String>,
        /// In-memory base text of modified markdown files (absent for files
        /// added in HEAD).
        base_markdown_sources: &'a FxHashMap<PathBuf, String>,
    },
}

/// Reusable unchanged CSS analytics state captured during HEAD's pass.
pub struct AuditCssDeltaState {
    unchanged_walk: CssWalkAccum,
    unchanged_class_inventory: CssClassInventory,
    unchanged_chunk: FusedChunk,
    unchanged_markdown_partial: Option<CssReferenceSurfacePartial>,
    markdown_walk_indices: FxHashMap<PathBuf, usize>,
    unchanged_font_found: Vec<bool>,
    unchanged_theme_unused_found: Vec<bool>,
    head_css_in_js_definers_empty: bool,
}

impl<'a> HealthDeltaMode<'a> {
    pub(crate) const fn is_replay(&self) -> bool {
        matches!(self, Self::Replay { .. })
    }

    pub(crate) const fn base_sources(&self) -> Option<&'a FxHashMap<PathBuf, String>> {
        match self {
            Self::Replay { base_sources, .. } => Some(base_sources),
            Self::Capture { .. } => None,
        }
    }
}

pub(super) struct ReplayFastCssDelta<'a> {
    pub(super) state: Box<AuditCssDeltaState>,
    pub(super) changed_files: &'a FxHashSet<PathBuf>,
    pub(super) base_sources: &'a FxHashMap<PathBuf, String>,
    pub(super) base_markdown_sources: &'a FxHashMap<PathBuf, String>,
}

pub(super) struct PreparedCssDelta<'a> {
    pub(super) capture_slot: Option<(&'a FxHashSet<PathBuf>, &'a AuditCssDeltaSlot)>,
    pub(super) replay_fast: Option<ReplayFastCssDelta<'a>>,
    pub(super) source_overrides: Option<&'a FxHashMap<PathBuf, String>>,
    pub(super) replay_changed: Option<&'a FxHashSet<PathBuf>>,
    pub(super) replay_markdown: Option<&'a FxHashMap<PathBuf, String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DeltaScope {
    Disabled,
    CaptureOnly,
    ReplayAllowed,
}

impl DeltaScope {
    pub(super) const fn for_scan(
        ctx: super::HealthScanCtx<'_>,
        scan_css_in_js: bool,
        capture_only: bool,
    ) -> Self {
        if scan_css_in_js || ctx.changed_files.is_some() || ctx.ws_roots.is_some() {
            Self::Disabled
        } else if capture_only {
            Self::CaptureOnly
        } else {
            Self::ReplayAllowed
        }
    }
}

pub(super) fn prepare_css_delta(
    delta_mode: Option<HealthDeltaMode<'_>>,
    scope: DeltaScope,
) -> PreparedCssDelta<'_> {
    match delta_mode {
        Some(HealthDeltaMode::Capture {
            changed_files,
            slot,
        }) if scope != DeltaScope::Disabled => PreparedCssDelta {
            capture_slot: Some((changed_files, slot)),
            replay_fast: None,
            source_overrides: None,
            replay_changed: None,
            replay_markdown: None,
        },
        Some(HealthDeltaMode::Replay {
            css_delta: Some(delta),
            changed_files,
            base_sources,
            base_markdown_sources,
        }) if scope == DeltaScope::ReplayAllowed && delta.head_css_in_js_definers_empty => {
            PreparedCssDelta {
                capture_slot: None,
                replay_fast: Some(ReplayFastCssDelta {
                    state: delta,
                    changed_files,
                    base_sources,
                    base_markdown_sources,
                }),
                source_overrides: Some(base_sources),
                replay_changed: Some(changed_files),
                replay_markdown: Some(base_markdown_sources),
            }
        }
        Some(HealthDeltaMode::Replay {
            css_delta: _,
            changed_files,
            base_sources,
            base_markdown_sources,
        }) => PreparedCssDelta {
            capture_slot: None,
            replay_fast: None,
            source_overrides: Some(base_sources),
            replay_changed: Some(changed_files),
            replay_markdown: Some(base_markdown_sources),
        },
        _ => PreparedCssDelta {
            capture_slot: None,
            replay_fast: None,
            source_overrides: None,
            replay_changed: None,
            replay_markdown: None,
        },
    }
}

pub(super) fn store_captured_css_delta(
    slot: &AuditCssDeltaSlot,
    walk_ref: &CssWalkAccum,
    inv: CssClassInventory,
    mut captured: super::markup_scan::CapturedFusedPass,
    head_css_in_js_definers_empty: bool,
) {
    let mut base_walk = walk_ref.clone();
    base_walk.tokens.reported_raw_style_values = None;
    for hit in &mut captured.chunk.tailwind_hits {
        hit.reported = true;
    }
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(Box::new(AuditCssDeltaState {
            unchanged_walk: base_walk,
            unchanged_class_inventory: inv,
            unchanged_chunk: captured.chunk,
            unchanged_markdown_partial: captured.markdown_partial,
            markdown_walk_indices: captured.markdown_walk_indices,
            unchanged_font_found: captured.font_found,
            unchanged_theme_unused_found: captured.theme_unused_found,
            head_css_in_js_definers_empty,
        }));
    }
}

pub(super) struct ReplayPass2State<'a> {
    unchanged_chunk: FusedChunk,
    unchanged_markdown_partial: Option<CssReferenceSurfacePartial>,
    markdown_walk_indices: FxHashMap<PathBuf, usize>,
    pre_fonts: Vec<bool>,
    pre_theme: Vec<bool>,
    changed_files: &'a FxHashSet<PathBuf>,
    base_sources: &'a FxHashMap<PathBuf, String>,
    base_markdown_sources: &'a FxHashMap<PathBuf, String>,
}

pub(super) fn prepare_css_walk_for_delta<'a>(
    files: &[fallow_types::discover::DiscoveredFile],
    ctx: super::HealthScanCtx<'_>,
    styling_artifacts: Option<&'a super::StylingAnalysisArtifacts>,
    scan_css_in_js_sources: bool,
    prepared: &mut PreparedCssDelta<'a>,
) -> (
    super::CssReportWalk<'a>,
    Option<CssClassInventory>,
    Option<ReplayPass2State<'a>>,
) {
    if let Some(replay) = prepared.replay_fast.take() {
        let state = *replay.state;
        (
            super::CssReportWalk::Fresh(Box::new(state.unchanged_walk)),
            Some(state.unchanged_class_inventory),
            Some(ReplayPass2State {
                unchanged_chunk: state.unchanged_chunk,
                unchanged_markdown_partial: state.unchanged_markdown_partial,
                markdown_walk_indices: state.markdown_walk_indices,
                pre_fonts: state.unchanged_font_found,
                pre_theme: state.unchanged_theme_unused_found,
                changed_files: replay.changed_files,
                base_sources: replay.base_sources,
                base_markdown_sources: replay.base_markdown_sources,
            }),
        )
    } else {
        let (walk, inv) = super::css_report_walk_with_overrides(
            files,
            ctx,
            styling_artifacts,
            scan_css_in_js_sources,
            prepared.source_overrides,
        );
        (walk, inv, None)
    }
}

pub(super) fn build_markup_delta_mode<'a>(
    replay_pass2: Option<ReplayPass2State<'a>>,
    prepared: &PreparedCssDelta<'a>,
    font_face_plan: Option<&super::FontFaceScanPlan>,
    theme_plan: Option<&super::ThemeUsageScanPlan>,
) -> super::markup_scan::MarkupDeltaMode<'a> {
    if let Some(replay) = replay_pass2 {
        if let Some(plan) = font_face_plan {
            plan.apply_pre_found(&replay.pre_fonts);
        }
        if let Some(plan) = theme_plan {
            plan.apply_pre_found_unused(&replay.pre_theme);
        }
        super::markup_scan::MarkupDeltaMode::ReplayFast(Box::new(
            super::markup_scan::MarkupReplayFast {
                unchanged_chunk: replay.unchanged_chunk,
                unchanged_markdown_partial: replay.unchanged_markdown_partial,
                markdown_walk_indices: replay.markdown_walk_indices,
                changed_files: replay.changed_files,
                base_sources: replay.base_sources,
                base_markdown_sources: replay.base_markdown_sources,
            },
        ))
    } else if let Some((delta_changed, _)) = prepared.capture_slot {
        super::markup_scan::MarkupDeltaMode::Capture(delta_changed)
    } else if let (Some(changed_files), Some(base_sources), Some(base_markdown_sources)) = (
        prepared.replay_changed,
        prepared.source_overrides,
        prepared.replay_markdown,
    ) {
        super::markup_scan::MarkupDeltaMode::ReplayFull {
            changed_files,
            base_sources,
            base_markdown_sources,
        }
    } else {
        super::markup_scan::MarkupDeltaMode::None
    }
}
