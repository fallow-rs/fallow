### Fixed

- **`fallow dead-code` no longer flags `cspell.config.ts`, `cspell.yaml`, or `.cspell.config.*` as unused files.** The cspell plugin now covers every config location cspell searches for, including the TypeScript variants, and credits their default export.
