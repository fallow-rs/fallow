//! The human lines of the diff-aware deltas of the review brief.

use super::ReviewDeltas;

/// Print the diff-aware deltas (6.A): boundary/cycle introduced and the
/// exports-aware public-API surface delta (batch-consolidated per R1). Caller
/// has already gated on `!quiet`.
pub(super) fn print_deltas_human(deltas: &ReviewDeltas) {
    for edge in &deltas.boundary_introduced {
        eprintln!("  new boundary edge: {edge} (not present at base)");
    }
    for cycle in &deltas.cycle_introduced {
        eprintln!("  new circular dependency: {cycle} (not present at base)");
    }
    if !deltas.public_api_added.is_empty() {
        eprintln!(
            "  public API surface widened by {} export{} (exports-aware)",
            deltas.public_api_added.len(),
            crate::report::plural(deltas.public_api_added.len()),
        );
    }
    if !deltas.public_api_removed.is_empty() {
        eprintln!(
            "  public API surface narrowed by {} export{} (exports-aware, breaking for external consumers)",
            deltas.public_api_removed.len(),
            crate::report::plural(deltas.public_api_removed.len()),
        );
        for removal in &deltas.public_api_removed {
            if removal.consumers.is_empty() {
                eprintln!("    removed {}", removal.export);
            } else {
                eprintln!(
                    "    removed {} (imported at base by {})",
                    removal.export,
                    removal.consumers.join(", ")
                );
            }
        }
    }
    if !deltas.public_api_changed.is_empty() {
        eprintln!(
            "  public API signatures changed: {} export{} (type-aware, review each)",
            deltas.public_api_changed.len(),
            crate::report::plural(deltas.public_api_changed.len()),
        );
        for key in &deltas.public_api_changed {
            eprintln!("    changed {key}");
        }
    }
    for line in crate::audit::manifest_deltas::workspace_change_lines(
        &deltas.workspace_package_added,
        &deltas.workspace_dependency_added,
    ) {
        eprintln!("{line}");
    }
    if !deltas.dependency_added.is_empty() {
        eprintln!(
            "  new third-party dependenc{}: {}",
            if deltas.dependency_added.len() == 1 {
                "y"
            } else {
                "ies"
            },
            crate::audit::manifest_deltas::dependency_key_names(&deltas.dependency_added)
        );
    }
    if !deltas.dependency_major_bumped.is_empty() {
        eprintln!(
            "  major version bump{}: {}",
            crate::report::plural(deltas.dependency_major_bumped.len()),
            crate::audit::manifest_deltas::dependency_key_names(&deltas.dependency_major_bumped)
        );
    }
}
