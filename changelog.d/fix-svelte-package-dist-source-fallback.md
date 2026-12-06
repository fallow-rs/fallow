### Fixed

- **Workspace imports of `svelte-package` libraries now resolve `dist/` targets to `src/lib/` (or `kit.files.lib`).** When a Svelte workspace package declares a `"svelte"` export condition, a top-level `"svelte"` field, `@sveltejs/package`, or a `svelte-package` script, compiled `dist/` targets fall back to the package's `kit.files.lib` directory (defaulting to `src/lib`), including `.svelte` component exports and pnpm virtual store paths.
  (Closes [#5888](https://github.com/fallow-rs/fallow/issues/5888))
