### Fixed

- **Imports read by a destructuring Svelte declaration tag are no longer reported as unused.** Fallow now credits the initializer and default values of `{const { a } = ...}`, `{const [a] = ...}` and destructuring `{@const ...}` tags, and treats the destructured names as local bindings. The first run after the upgrade rebuilds the extraction cache. (Closes [#8039](https://github.com/fallow-rs/fallow/issues/8039))
