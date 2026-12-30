### Fixed

- **Imports read by a Svelte `{let ...}` declaration tag are no longer reported as unused.** Fallow now analyzes Svelte 5.64 `{let ...}` template declaration tags alongside `{const ...}` and `{@const ...}`, crediting initializer and default-value reads and treating declared names as template locals. The first run after the upgrade rebuilds the extraction cache. (Closes [#8053](https://github.com/fallow-rs/fallow/issues/8053))
