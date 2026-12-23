### Fixed

- **`svelte.config.js` is used in a Svelte project without SvelteKit.** Vite, Astro and `svelte-check` load this file by name. Fallow knew it only in a project with `@sveltejs/kit`, and reported it as an unused file elsewhere. A new built-in `svelte` plugin marks `svelte.config.{js,cjs,mjs,ts,mts}` as used. (Closes [#7376](https://github.com/fallow-rs/fallow/issues/7376))
