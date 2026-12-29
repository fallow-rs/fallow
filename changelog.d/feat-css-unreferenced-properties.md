### Added

- **Review CSS custom properties with no observed references.** `fallow health --css` previews names and locations. JSON groups declarations across themes. The scan now recognizes references inside `var()` fallbacks. These candidates do not affect the grade. (Closes [#7915](https://github.com/fallow-rs/fallow/issues/7915))
