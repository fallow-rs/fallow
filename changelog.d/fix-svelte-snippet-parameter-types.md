### Fixed

- **A type that only a Svelte snippet parameter annotation reads is no longer
  reported as unused.** Fallow now reads annotations such as
  `{#snippet row(item: MyType)}`.
  (Closes [#8079](https://github.com/fallow-rs/fallow/issues/8079))
