### Changed

- **Fallow warns about options that version 4 will reject or start using.**
  `fallow migrate v4` removes ignored options from scripts and CI arguments
  and adds `architecture` to bare analysis lists where needed to preserve
  the reports. It leaves dynamic commands and impact traces with a baseline
  growth gate for manual review. When pruning only duplication baselines,
  the suggested command omits type-aware options that have no effect.
  (Closes [#6883](https://github.com/fallow-rs/fallow/issues/6883))
