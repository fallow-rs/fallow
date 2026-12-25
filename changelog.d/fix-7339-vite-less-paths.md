### Fixed

- **Resolve Vite `css.preprocessorOptions.less.paths` and Less working-directory imports.**
  Vite-based configs (Vite, Vitest, Astro, Nuxt, VitePress, and electron-vite) now extract `css.preprocessorOptions.less.paths` into `StyleLoadPaths` for Less stylesheets.
  Less imports search those configured directories first and then fall back to the working directory, resolving `.less` and `.css` targets without Sass partials.
  (Closes [#7339](https://github.com/fallow-rs/fallow/issues/7339))
