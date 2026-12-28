### Fixed

- **`fallow dead-code` resolves CSS imports when a package lists `types` first.**
  CSS imports prefer the `style` export and ignore type declarations.
  (Closes [#7852](https://github.com/fallow-rs/fallow/issues/7852))
