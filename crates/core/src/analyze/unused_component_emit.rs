//! Detection of unused Vue `<script setup>` `defineEmits` events: a declared
//! emit event EMITTED nowhere inside its own single-file component: no
//! `emit('<name>')` call in the script, and no `emit` or `$emit` call in the
//! template. The template `@event` is the PARENT listening, not an emit.
//!
//! Single-file finding, zero-FP doctrine. The harvest + usage flag lives on
//! `ModuleInfo.component_emits` (set during extraction); this detector only reads
//! it, applies the dep gate and the whole-file abstain ladder, and emits one
//! finding per genuinely-unused event.
//!
//! A write of a VueUse `useVModel` / `useVModels` ref also marks its
//! `update:<key>` event as used, because the ref setter emits the event (see
//! `sfc_use_vmodel` in the extract crate).
//!
//! Abstain ladder (each abstains the WHOLE file's emit findings):
//! - no declared events harvested (the field is empty).
//! - `has_unharvestable_emits`: an imported, generic, merged or composed
//!   `defineEmits<MyEmits>()` type, or a computed or spread event name.
//! - `has_dynamic_emit`: an `emit(<nonLiteral>)` call (event unknowable), the
//!   emit function as a value in the template, or a second way to emit, such as
//!   `getCurrentInstance()`.
//! - `has_emit_whole_object_use`: the script passes, returns or spreads the
//!   emit binding.
//! - `has_define_model`: `defineModel` creates implicit `update:x` emits, so a
//!   file with `defineModel` must abstain emits too (reuses the props flag).

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::ModuleInfo;

use crate::discover::FileId;
use crate::graph::{ModuleGraph, ModuleNode};
use crate::results::UnusedComponentEmit;

use super::predicates::component_name_for;
use super::{LineOffsetsMap, byte_offset_to_line_col};

/// Find Vue `<script setup>` `defineEmits` events emitted nowhere in their own
/// SFC. Returns empty unless the project declares `vue` / `@vue/runtime-core` /
/// `nuxt`.
#[must_use]
pub fn find_unused_component_emits(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    declared_deps: &FxHashSet<String>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> Vec<UnusedComponentEmit> {
    let gated = declared_deps.contains("vue")
        || declared_deps.contains("@vue/runtime-core")
        || declared_deps.contains("nuxt");
    if !gated {
        return Vec::new();
    }

    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        modules.iter().map(|m| (m.file_id, m)).collect();

    let mut findings = Vec::new();
    for node in graph.modules() {
        if !node.is_reachable() {
            continue;
        }
        if !is_vue_file(&node.path) {
            continue;
        }
        let Some(module) = modules_by_id.get(&node.file_id) else {
            continue;
        };
        collect_module_unused_component_emits(node, module, line_offsets_by_file, &mut findings);
    }

    fallow_types::sort_rows(&mut findings, |a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.emit_name.cmp(&b.emit_name))
    });
    findings
}

fn collect_module_unused_component_emits(
    node: &ModuleNode,
    module: &ModuleInfo,
    line_offsets_by_file: &LineOffsetsMap<'_>,
    findings: &mut Vec<UnusedComponentEmit>,
) {
    if module.component_emits().is_empty() || component_abstains_emits(module) {
        return;
    }

    let component_name = component_name_for(&node.path);
    for emit in module.component_emits() {
        if emit.used {
            continue;
        }
        let (line, col) =
            byte_offset_to_line_col(line_offsets_by_file, node.file_id, emit.span_start);
        findings.push(UnusedComponentEmit {
            path: node.path.clone(),
            component_name: component_name.clone(),
            emit_name: emit.name.clone(),
            line,
            col,
        });
    }
}

fn component_abstains_emits(module: &ModuleInfo) -> bool {
    // Any signal that an event could be emitted indirectly skips the file.
    module.has_unharvestable_emits()
        || module.has_dynamic_emit()
        || module.has_emit_whole_object_use()
        || module.has_define_model()
}

/// Whether the path is a Vue SFC (`.vue`).
fn is_vue_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some("vue")
}
