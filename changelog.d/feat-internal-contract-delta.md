### Added

- **`fallow audit --brief` reports syntactic export contract deltas in `deltas.contract_deltas`.**
  For each changed TypeScript, JavaScript, Vue, Svelte, or Astro file, the brief lists exports whose shape changed with normalized old and new signatures, declaration line, uncapped non-diff consumer files in `consumers`, and optional in-diff consumer files in `consumers_in_diff`.
  Added and removed exports appear in separate lists, and deleted files report unchanged consumers that still import them.
  Body-only, comment-only, and formatting-only edits produce zero changed contracts.
  Incomplete is the default when syntactic analysis cannot prove an export stayed unchanged (inferred return types, unannotated values, indirect or multi-hop referenced type changes, CommonJS exports, or unmodeled export forms), reported in `incomplete` with a reason.
