### Added

- **Review CSS custom properties with no observed references.** `fallow health --css` previews names and locations. JSON groups declarations across themes. The inventory and unreferenced count also recognize `if(style())` queries, `@supports`, `@apply`, and Sass, Less, or PostCSS style blocks without changing `@property` registration checks or the grade. Partial scans keep the local summary count and omit named rows. (Closes [#7915](https://github.com/fallow-rs/fallow/issues/7915))
