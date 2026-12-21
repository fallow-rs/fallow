### Fixed

- `fallow init` rejects unsupported explicit `--format` values with exit code 2 before it writes any files. Only `--format human` is valid for `fallow init`.
- `fallow project info`, `fallow project workspaces`, and `fallow project boundaries` reject unsupported `--format` values with exit code 2 instead of printing human output. Only `--format human` and `--format json` are valid for these commands.
- `fallow project boundaries` writes its human report to stdout instead of stderr.
