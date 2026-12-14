### Changed

- **Fallow warns about options and config keys that change in v4.**
  Use `--format` in place of `--output` and `baselines` in place of the
  three `audit` baseline keys. The v3 reports and exit codes stay the same.
- The Node bindings and the TypeScript declarations mark deprecated names.
  The GitHub Action and GitLab template warn about `check` and `circular-deps`.
