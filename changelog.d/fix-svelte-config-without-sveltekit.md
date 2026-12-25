### Fixed

- **`fallow dead-code` no longer reports `svelte.config.*` as unused in a Svelte
  project without SvelteKit.** `@sveltejs/vite-plugin-svelte` and `svelte-check`
  load this file by name. A new Svelte plugin keeps the file and credits the
  packages that it imports.
  (Closes [#7376](https://github.com/fallow-rs/fallow/issues/7376))
