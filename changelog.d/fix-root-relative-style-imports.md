### Fixed

- **A root-relative import in a stylesheet or a component file resolves.** Vite
  reads `@import "/src/styles/theme.css"` from the root directory of the
  application. Fallow reported the import as `unresolved-import` and the
  stylesheet as `unused-file`. This applies to `.css`, `.scss`, `.sass` and
  `.less` files, to CSS and Sass blocks of `.vue` and `.svelte` files, and to the
  scripts of `.vue`, `.svelte` and `.astro` files. A Sass import also finds a
  partial, and a plain CSS import also finds a file of the `public` directory.

  Fallow now also sees the packages that such a stylesheet imports. You can see
  new `dev-dependency-in-production` findings for them. (Closes
  [#7322](https://github.com/fallow-rs/fallow/issues/7322))
- **The `~/` alias of a Nuxt 3 project with an `app` directory names the
  project directory.** Fallow used `app` for each version of Nuxt. Nuxt 3 uses
  `app` only with `future.compatibilityVersion: 4`, so Fallow reported
  `~/utils/date` as `unresolved-import`. (Refs
  [#7322](https://github.com/fallow-rs/fallow/issues/7322))
