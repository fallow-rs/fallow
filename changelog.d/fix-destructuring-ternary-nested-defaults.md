### Fixed

- **Vue and Svelte templates bind the correct names when destructuring with nested or conditional defaults.** Fallow credits the imports read by conditional defaults and treats names declared by nested patterns with defaults as local bindings. The first run after the upgrade rebuilds the extraction cache. (Closes [#8054](https://github.com/fallow-rs/fallow/issues/8054))
