### Fixed

- **Imports read by a Svelte `{let ...}` declaration tag are no longer reported as unused.** Fallow now reads `{let ...}` tags in the same way as `{const ...}` and `{@const ...}` tags. All three tags now also credit the initializer and the types of an annotation such as `rows: Row[]`. An import that only shares its name with a declared local no longer counts as used. The first run after the upgrade rebuilds the extraction cache. (Closes [#8053](https://github.com/fallow-rs/fallow/issues/8053))
