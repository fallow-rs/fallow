//! Explain the optional inventory separately from finding severity metadata.
pub fn explain() -> fallow_output::ExplainOutput {
    fallow_output::ExplainOutput {
        id: "fallow/shared-state".to_owned(),
        name: "Shared-state inventory".to_owned(),
        summary: "Direct imported property writes and custom global access sites".to_owned(),
        rationale: "An imported-property write points to a runtime ESM binding declaration. A global group collects reads and writes across different non-test files targeting the same global root and direct property. Neither observation proves a runtime dependency, shared runtime state, or unsafe execution order, and observations do not affect finding totals, severity, health scores, gates, or automatic fixes.".to_owned(),
        example: "import {state} from './owner'; state.value = 1; // imported property write\nwindow.custom = 1; // grouped with window.custom reads in another source file".to_owned(),
        example_files: Vec::new(),
        example_base_files: Vec::new(),
        how_to_fix: "Review state ownership and initialization order manually. Suppress intentional sites with `fallow-ignore-next-line shared-state`, or allowlist globals via `sharedStateAllowlist` entries such as `[\"window\", \"custom\"]`. Aliases, dynamic keys, type-only imports, ambiguous origins, and mutator calls are not tracked.".to_owned(),
        docs: "https://fallow.tools/docs/cli/architecture".to_owned(),
    }
}
