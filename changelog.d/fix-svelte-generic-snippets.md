### Fixed

- **A type that only a generic Svelte snippet reads is no longer reported as
  unused.** Fallow now reads snippets such as
  `{#snippet row<T extends Row>(item: T)}`, and parameter lists that end with a
  `//` comment.
  (Closes [#8091](https://github.com/fallow-rs/fallow/issues/8091))
