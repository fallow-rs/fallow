### Added

- **Steiger built-in plugin.** Fallow now detects `steiger` projects, keeps cosmiconfig files (`steiger.config.*`, `.steigerrc*`, `.config/steigerrc*`) alive at the package root and project root, recognizes `steiger --config`/`-c` script arguments and inline `package.json` config, credits packages imported from Steiger config files, and treats `steiger` as a file-target linter tool. (Closes [#8062](https://github.com/fallow-rs/fallow/issues/8062))

### Changed

- **Config migration plugin tables updated.** `fallow migrate` now recognizes `steiger` as a built-in plugin, maps `next-mdx`, `nuxtjs-i18n`, and `tanstack-start` to their existing built-in plugins (`nextjs`, `nuxt`, `tanstack-router`), and recognizes `babel-node` and `cloudflare` as unsupported tool sections instead of emitting unknown-key warnings.
