### Fixed

- **`fallow migrate v4` rejects mismatched production baselines before writing files.** When a legacy baseline's saved production scope disagrees with the configured `production` setting, `migrate v4` returns a planning error. The error names the baseline path, both modes, and recovery steps.
- **`fallow migrate v4` reports shadowed secondary config files with legacy v3 settings.** Sibling root configs such as `fallow.toml`, `.fallow.toml`, and `.fallowrc.jsonc` receive migration notes. The migration leaves those files unchanged.
- **`fallow migrate v4` no longer emits duplicate `Justfile` and `justfile` notes on case-insensitive filesystems.** Root task-runner discovery enumerates actual directory entries, so each file appears once with its real name.
