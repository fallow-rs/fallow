### Fixed

- **Root `yarn.config.cjs` is detected in Yarn 4+ projects without a `packageManager` field.** When root `package.json` omits `packageManager`, discovery inspects the root `yarn.lock` `__metadata.version` header (`>= 8`) using the guarded lockfile reader and treats root `yarn.config.cjs` as a support entry. (Closes [#7997](https://github.com/fallow-rs/fallow/issues/7997))
