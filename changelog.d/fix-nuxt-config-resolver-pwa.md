### Fixed

- **A file in a `createResolver` call is a used file.** Fallow reported
  `mocks/class.ts` as unused when a Nuxt config or a Nuxt module named it only
  with `resolve('./mocks/class')` of `createResolver(import.meta.url)`. A static
  path in such a call now keeps the file and its exports in use. This also
  applies to `createResolver` of `astro-integration-kit`. The first run after
  the update builds the parse cache again.
  (Closes [#7213](https://github.com/fallow-rs/fallow/issues/7213))
- **The service worker in the `pwa` key of a Nuxt config is an entry point.**
  Fallow reported the `injectManifest` worker and its imports as unused. It now
  reads `srcDir`, `filename` and `swSrc`, also when the config imports the
  options from a local file.
  (Closes [#7214](https://github.com/fallow-rs/fallow/issues/7214))
- **A `VitePWA` call with a computed `disable` option keeps its service worker.**
  With `disable: isDev`, Fallow reported the source of the worker as unused. Only
  `disable: true` and `selfDestroying: true` now remove the entry point.
