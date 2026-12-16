### Fixed

- **`fallow health --runtime-coverage` checks every new finding even with `--top`.**
  The gate and its JSON outcome include findings beyond the display limit.
  Fallow applies the baseline to findings and the diff to hot paths before
  limiting the rows it displays.
  (Closes [#6711](https://github.com/fallow-rs/fallow/issues/6711))
