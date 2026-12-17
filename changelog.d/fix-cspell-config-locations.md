### Fixed

- **`fallow dead-code` no longer flags `cspell.config.ts`, `cspell.yaml`, or `.cspell.config.*` as unused files.** The cspell plugin now covers the root config locations that cspell searches, including the TypeScript variants, and credits their default export. Thanks [@tannn86](https://github.com/tannn86) for the patch.
