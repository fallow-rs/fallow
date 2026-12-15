### Breaking

- **Import Rust analysis options and runners from `fallow_engine::programmatic`.**
  `fallow_engine::programmatic::run_dupes` replaces `fallow_api::run_duplication`.
  The TypeScript and similar-code clients stay in `fallow_api`.
- **Supply `AnalysisOptions::semantic_refinement` for type-aware dead-code analysis.**
  If you set `type_aware.enabled = Some(true)`, set `semantic_refinement` to
  `Some(fallow_api::refine_programmatic_dead_code)`. Without this callback,
  `run_dead_code` returns an error.
