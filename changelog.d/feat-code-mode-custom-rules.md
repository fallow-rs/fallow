### Added

- **Code configs can declare `customRules`.** A custom rule in `fallow.config.{ts,mts,js,mjs}` queries the module graph (`ctx.graph`) and the import and export facts (`ctx.facts`), and reports `policy-violation` findings of kind `custom`. The findings use the same severities, overrides, suppression comments, and output formats as rule packs. The rules run only when code configs are allowed (`--code-config allow` or `FALLOW_CODE_CONFIG=allow`). A rule that throws, takes longer than 30 seconds, or reports a path outside the project stops the run with exit code 2.
