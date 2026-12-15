### Fixed

- **Oxlint plugin now reads config files passed to `oxlint --config` or `-c` in package scripts.** Fallow credits `jsPlugins`, `overrides[].jsPlugins`, `extends`, and local plugin files from those configs. This covers JSON, JSONC, extensionless JSONC, and JS/TS config files in root and workspace scripts. (Closes [#6621](https://github.com/fallow-rs/fallow/issues/6621))
