### Breaking

- `fallow audit` now counts `invalid-suppression-marker` and
  `invalid-threshold-override` findings. With the default gate, only new
  findings affect the verdict. An error fails the audit. A warning fails
  it with `--fail-on-findings`. With `--ci` or `audit.failOnFindings`, an
  audit that passed in 3.x can fail on a new invalid comment.
  (Closes [#6789](https://github.com/fallow-rs/fallow/issues/6789))
