### Fixed

- **Fallow reads the Sass and Less load paths of a Vite config.** A stylesheet
  import through such a directory gave a false `unresolved-import`, and the
  imported file a false `unused-file`. Fallow now reads `loadPaths` and
  `includePaths` of `css.preprocessorOptions.scss` and `.sass`, and `paths` of
  `css.preprocessorOptions.less`. It reads the Sass option that the installed
  version of Vite uses: `loadPaths` for Vite 7 and later, and `includePaths` for
  the legacy Sass API of Vite 6 and earlier. That API also reads the working
  directory of the build. This also applies to the Vite options
  of Vitest, Astro, Nuxt, VitePress and electron-vite.

  A Less import also reads the working directory of the build, as Less does
  without an option. When Fallow cannot read the load paths, it reports no
  `unresolved-import` for a bare name such as `@use "theme"`. (Closes
  [#7339](https://github.com/fallow-rs/fallow/issues/7339))
