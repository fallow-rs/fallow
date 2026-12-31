### Fixed

- **An import that only a Svelte snippet parameter default reads is no longer
  reported as unused.** Fallow now reads default values such as
  `{#snippet row({ item = flag ? x : y })}`.
  (Closes [#8074](https://github.com/fallow-rs/fallow/issues/8074))
