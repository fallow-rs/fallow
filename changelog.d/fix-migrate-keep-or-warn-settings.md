### Fixed

- **`fallow migrate` keeps the default checks when `include` only adds issue types.** A list with only `nsExports`, `nsTypes` or `classMembers` could disable every check.
- **`fallow migrate` reports each config file it cannot read and continues with the other tools.** It reads JavaScript selector rules from the exported object. It tells you which files need conversion to JSON.
- **`fallow migrate` keeps more settings for exports, unresolved imports and cycles.** It lists export kinds and regular expressions that it cannot translate. It also explains when a cycle through a top-level `await import()` can still appear.
