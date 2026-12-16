### Breaking

- **Saved health baselines change how audit checks growth.**
  `fallow health --save-baseline` records function values and file lengths
  in `health.anchors`. Fallow 3.58 and earlier reject that key.
  With `audit.worsened` set to `error`, a small increase can pass and
  several small increases can fail. Set `audit.worsenedTolerance` to
  change the margins. Without an anchor, audit keeps the comparison
  with the base of the change.
  (Closes [#6657](https://github.com/fallow-rs/fallow/issues/6657))
