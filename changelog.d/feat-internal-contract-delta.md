### Added

- **`fallow audit --brief` reports syntactic export contract deltas in `deltas.contract_deltas`.**
  For each changed TypeScript or JavaScript file, the brief lists exports whose shape changed with normalized old and new signatures, declaration line, and uncapped consumer files resolved through barrel re-exports.
  Added and removed exports appear in separate lists.
  Body-only, comment-only, and formatting-only edits produce zero changed contracts.
  Cases that syntactic analysis cannot prove (inferred return types with body edits, unannotated value changes, or unchanged signatures referencing types changed in the diff) appear explicitly in `incomplete` with a reason.
