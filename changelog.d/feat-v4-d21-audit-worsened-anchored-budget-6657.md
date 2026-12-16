### Changed

- **Audit limits cumulative complexity growth with saved health anchors.**
  Run `fallow health --save-baseline` to record the values. Set
  `audit.worsenedTolerance` to change the margins. Without an anchor,
  audit keeps the comparison with the base of the change.
  (Closes [#6657](https://github.com/fallow-rs/fallow/issues/6657))
