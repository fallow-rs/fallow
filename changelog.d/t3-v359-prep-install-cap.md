### Fixed

- The v3 GitHub Action and GitLab CI template use `fallow@^3` when no
  version input or usable project dependency selects the CLI version.
- `fallow migrate v4` writes the duplication settings that v4 checks when
  it loads a baseline. This prevents an exit code of 2 after migration.
