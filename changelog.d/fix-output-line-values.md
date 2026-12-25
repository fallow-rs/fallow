### Fixed

- **Text commands now use the shared line-escaping helpers for project values.** Commands such as `flags`, `guard`, `trace`, `inspect`, `fix`, `audit`, `similar-code`, `security`, `project`, and `config rule-pack` now escape control characters and line breaks in file paths, flag names, zone names, and rule-pack names so each value stays on its line and in its Markdown table cell.
- **GitLab CI template now checks job output files before writing them.** The template rejects symlinks or non-regular files at `gl-code-quality-report.json`, `fallow-codequality-stderr.log`, and `fallow-gates.env` with exit code 2, and `ci/scripts/mutation.sh` removes any existing symlink before writing `.fallow/mutation/ci-cache-key`.
