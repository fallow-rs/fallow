### Added

- Add the `fallow/config` subpath export (`npm/fallow/config.mjs` and generated `readonly` `npm/fallow/types/config.d.ts`) with zero-mutation `defineConfig`, `definePlugin`, and `defineRule` helpers.
- Support inline rule-pack objects alongside file paths in `rulePacks`, with custom deserialization that preserves exact unknown-field errors and full audit cache and weakening parity.
- Add `denyNames` (mutually exclusive with `allowNames`) and `matchSubpaths` (default `true`) to `banned-import` rule-pack rules for exact-root specifier and named-import bans.
