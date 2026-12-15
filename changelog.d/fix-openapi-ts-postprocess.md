### Fixed

- **The `openapi-ts` plugin now activates for `@hey-api/openapi-ts` and reads `output.postProcess` commands.** Fallow marks c12 `openapi-ts` config files as used, maps the `openapi-ts` binary to `@hey-api/openapi-ts`, and parses JS, TS, JSON, and JSONC configs to credit post-process scripts and tool dependencies from `output.postProcess`, `output.format`, and `output.lint`. (Closes [#6635](https://github.com/fallow-rs/fallow/issues/6635))
