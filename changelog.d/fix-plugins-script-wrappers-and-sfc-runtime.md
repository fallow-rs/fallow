### Fixed

- **Fallow credits the packages that an ESLint flat config names through
  `FlatCompat`.** The names in `compat.extends(...)`, `compat.plugins(...)` and
  `compat.config({ ... })` follow the same rules as an `.eslintrc` file.
- **Fallow credits Storybook addons, frameworks and builders in a resolver
  call.** Examples are `getAbsolutePath("@storybook/addon-docs")`,
  `require.resolve(...)` and `import.meta.resolve(...)`.
- **Fallow reads the command behind more script wrappers.** The wrappers are
  `c8`, `nyc`, `env-cmd`, `nodemon --exec`, `start-server-and-test`,
  `cross-env-shell`, `lerna exec`, `percy exec`, `onchange`, `chokidar -c`,
  `tsc-watch --onSuccess`, `doppler run`, `op run`, `infisical run`,
  `firebase emulators:exec`, `xvfb-run`, `time`, `nice`, `sh -c` and `bash -c`.
  The options of a wrapper no longer become entry files.
- **Fallow credits `vue` and `svelte` when a package has a reachable `.vue` or
  `.svelte` file.** The compiled component imports the package.
- **Fallow keeps local modules that a Jest, Vitest or Next.js config names.**
  Examples are the Jest `transform` and `resolver` files, the Vitest `runner`
  and `coverage.customProviderModule` files, and the Next.js
  `images.loaderFile` and `cacheHandler` files.
- **Fallow reads more Nuxt conventions.** It keeps `app/router.options.*`,
  `server/tasks/`, the files in `serverHandlers` and `nitro.plugins`, and the
  files of `@nuxtjs/i18n`. A relative path in `imports.dirs` now resolves
  against the source directory. With `@pinia/nuxt`, each named export in
  `stores/` is an auto-import.
- **Fallow reads more of an Astro project.** It keeps `src/live.config.*` and
  the `layout` file of a Markdown page, and it applies `vite.resolve.alias`.
- **Fallow credits more route exports.** These are `unstable_middleware` and
  `unstable_clientMiddleware` in React Router 7, and `experimental_ppr` in
  Next.js.
- **Fallow reads more alias forms in a Vite config.** It reads a local variable
  in a returned `mergeConfig(...)`, a named function in `defineConfig(...)`,
  `path.join(process.cwd(), ...)`, and a path with a string added to it.
- **Fallow credits the target of a package alias in Vite and webpack.** For
  `react: "preact/compat"`, it credits `preact` and does not report `react` as
  unlisted or unresolved.
- **An exact alias of a package no longer captures its subpaths.** With
  `/^@scope\/ui$/` in Vite or `react$` in webpack, an import of a subpath such as
  `@scope/ui/styles.css` still loads the package.
- **Fallow credits Prettier plugins in `overrides` and the nyc `extends`
  packages.** It reads the nyc config from `package.json`, `.nycrc*` and
  `nyc.config.*`.
