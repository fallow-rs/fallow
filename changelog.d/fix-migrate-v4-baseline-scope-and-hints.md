### Fixed

- **`fallow migrate v4` rejects unmarked legacy baselines when config enables `production`.** When the upgraded config enables `production` and a legacy baseline lacks `"production"` in `scope_reasons`, `migrate v4` returns a planning error before writing files. Saved production baselines stay valid under default config.
- **`fallow migrate v4` reports shadowed secondary config files with legacy v3 settings.** Sibling root configs such as `fallow.toml`, `.fallow.toml`, and `.fallowrc.jsonc` receive migration notes. Already-valid v4 siblings do not trigger warnings, and the migration leaves shadowed files unchanged.
- **`fallow migrate v4` no longer emits duplicate `Justfile` and `justfile` notes on case-insensitive filesystems.** Root task-runner discovery enumerates actual directory entries and matches `justfile` case-insensitively, so each file appears once with its real name.
