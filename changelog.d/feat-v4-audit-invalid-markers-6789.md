### Fixed

- `fallow audit` now counts `invalid-suppression-marker` and
  `invalid-threshold-override` findings. With the default gate, only new
  findings affect the verdict. An error fails the audit. A warning fails
  it with `--fail-on-findings` or `--ci`.
  (Closes [#6789](https://github.com/fallow-rs/fallow/issues/6789))
