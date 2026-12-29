### Fixed

- **Count mixed-case CSS variable reads.** `health --css` recognizes `VAR(--brand)` and `Var(--brand)` while keeping `--brand` and `--Brand` distinct. (Closes [#7985](https://github.com/fallow-rs/fallow/issues/7985))
