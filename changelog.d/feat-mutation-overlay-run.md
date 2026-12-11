### Added

- `fallow mutation --mutants` runs authored edits without a switch host as whole-file overlays after the switch run, reporting `result.mode: "overlay"` and `timings.overlay_ms` while keeping the scored mutation report unchanged ([#6084](https://github.com/fallow-rs/fallow/issues/6084)).
