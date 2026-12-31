### Fixed

- **`unused-dependency` no longer reports the packages of
  `serverExternalPackages` in a Next.js config.** Next.js resolves these
  packages from the app at run time, for example when another package imports
  them, so an app declares them without an import. The older name
  `experimental.serverComponentsExternalPackages` counts too.
  (Closes [#8099](https://github.com/fallow-rs/fallow/issues/8099))
