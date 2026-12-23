//! The identity overlay of a coverage map with an input source map: eager
//! `InputMapCoverage::Compose` composition and deferred remapping agree.

use std::collections::BTreeMap;

use fallow_coverage_extensions::{ExtensionOptions, instrument};
use oxc_coverage_instrument::{
    InputMapCoverage, InputSourceMap, InstrumentOptions, RangeEnds, RemapOptions, SourceMaps,
    remap_coverage, remap_coverage_map,
};

/// An input source map that the instrumenter composes into the coverage map.
fn composed_input(json: impl Into<String>) -> InputSourceMap {
    InputSourceMap::new(json).with_coverage(InputMapCoverage::Compose {
        range_ends: RangeEnds::default(),
    })
}

fn overlay() -> ExtensionOptions {
    ExtensionOptions::default().with_function_identity_overlay(true)
}

/// Source map with one `getMapping` segment per line, at column 0 onto the
/// same original line. Every span on a line then resolves to that line's full
/// token range, so distinct generated spans collapse onto one original
/// location.
fn line_anchored_map(lines: usize, source_content: &str) -> String {
    let mappings = (0..lines)
        .map(|i| if i == 0 { "AAAA" } else { "AACA" })
        .collect::<Vec<_>>()
        .join(";");
    format!(
        r#"{{"version":3,"sources":["src/app.ts"],"sourcesContent":[{source_content:?}],"mappings":"{mappings}","names":[]}}"#,
    )
}

#[test]
fn compose_function_fold_conflict_drops_overlay() {
    // Two arrows fold onto one decl under the line-anchored map, but their
    // identities differ (names `f` / `g`, distinct generated decl columns). The
    // deferred merge detects the conflict and drops the whole overlay; the
    // eager path must record the conflict at fold time and drop it the same
    // way, so both overlays are `None`.
    let generated = "const f = () => 1, g = () => 2;\n";
    let input_sm = line_anchored_map(generated.lines().count(), generated);
    let eager = instrument(
        generated,
        "mod.ts",
        &InstrumentOptions::default().with_input_source_map(Some(composed_input(input_sm.clone()))),
        &overlay(),
    )
    .unwrap();
    let lazy_instrumented = instrument(
        generated,
        "mod.ts",
        &InstrumentOptions::default().with_input_source_map(Some(InputSourceMap::new(input_sm))),
        &overlay(),
    )
    .unwrap();
    let lazy = remap_coverage_map(
        &BTreeMap::from([("mod.ts".to_string(), lazy_instrumented.coverage_map)]),
        SourceMaps::Embedded,
        RemapOptions::new().with_drop_unmapped(true),
    )
    .remove("src/app.ts")
    .expect("lazy remap lands on the original path");

    assert!(
        eager.coverage_map.x_fallow_function_map.is_none(),
        "the eager fold of two differing identities drops the overlay"
    );
    assert!(
        lazy.x_fallow_function_map.is_none(),
        "the deferred merge also drops the overlay on the identity conflict"
    );
}

#[test]
fn compose_input_source_map_preserves_function_identity_overlay() {
    // The function-identity overlay is built before composition and the remap
    // pipeline does not rewrite it, so the eager overlay must equal the overlay
    // produced by instrument-then-remap. This keeps the `fallow:fn:<hex>` join
    // keys stable across the eager and lazy paths. The lazy side uses the same
    // `drop_unmapped: true` policy the eager path applies, so the parity
    // assertion stays symmetric; the identity map here maps every position, so
    // nothing is dropped on either side.
    let intermediate = "function add(a, b) {\n  return a + b;\n}\n";
    let original_ts = "function add(a: number, b: number): number {\n  return a + b;\n}\n";
    let input_sm = format!(
        r#"{{"version":3,"sources":["src/app.ts"],"sourcesContent":[{original_ts:?}],"mappings":"AAAA;AACA;AACA","names":[]}}"#,
    );

    let eager = instrument(
        intermediate,
        "intermediate.js",
        &InstrumentOptions::default().with_input_source_map(Some(composed_input(input_sm.clone()))),
        &overlay(),
    )
    .unwrap();

    let lazy_instrumented = instrument(
        intermediate,
        "intermediate.js",
        &InstrumentOptions::default().with_input_source_map(Some(InputSourceMap::new(input_sm))),
        &overlay(),
    )
    .unwrap();
    let lazy = remap_coverage(
        &lazy_instrumented.coverage_map,
        SourceMaps::Embedded,
        RemapOptions::new().with_drop_unmapped(true),
    )
    .expect("lazy remap succeeds");

    assert!(
        eager.coverage_map.x_fallow_function_map.is_some(),
        "overlay survives eager compose"
    );
    assert_eq!(
        serde_json::to_value(&eager.coverage_map.x_fallow_function_map).unwrap(),
        serde_json::to_value(&lazy.x_fallow_function_map).unwrap(),
        "overlay must be identical across eager and lazy paths"
    );
}

#[test]
fn compose_input_source_map_prunes_overlay_for_dropped_functions() {
    // When eager compose drops an unmapped function, its
    // `x_fallow_functionMap` entry drops with it, keeping the overlay 1:1 with
    // `fnMap`. The input map only maps generated line 1, so `drop` (line 2) is
    // pruned while `keep` (line 1) survives.
    let intermediate = "function keep() { return 1; }\nfunction drop() { return 2; }\n";
    let original_ts = "export function keep() { return 1; }\n"; // one line
    let input_sm = format!(
        r#"{{"version":3,"sources":["src/app.ts"],"sourcesContent":[{original_ts:?}],"mappings":"AAAA","names":[]}}"#,
    );

    let eager = instrument(
        intermediate,
        "intermediate.js",
        &InstrumentOptions::default().with_input_source_map(Some(composed_input(input_sm))),
        &overlay(),
    )
    .unwrap();

    let fn_names: Vec<&str> = eager
        .coverage_map
        .fn_map
        .values()
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(
        fn_names,
        vec!["keep"],
        "the unmapped function is dropped from fnMap"
    );

    let overlay = eager
        .coverage_map
        .x_fallow_function_map
        .expect("overlay survives eager compose");
    assert_eq!(
        overlay.keys().collect::<Vec<_>>(),
        eager.coverage_map.fn_map.keys().collect::<Vec<_>>(),
        "overlay stays 1:1 with fnMap; the dropped function leaves no orphan entry",
    );
}
