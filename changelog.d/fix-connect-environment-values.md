### Fixed

- **`fallow ci` GitHub commands now read `GITHUB_API_URL` before falling back to `https://api.github.com`.** `post-pr-comment`, `post-review`, `reconcile-review`, and `post-check-run` select `--api-url`, then a non-empty `GITHUB_API_URL`, then `https://api.github.com`.
- **Unknown non-empty values of `FALLOW_TELEMETRY` now turn telemetry off.** An empty value still counts as unset, while any unrecognized non-empty value (such as `no` or `none`) now resolves to `off` instead of falling back to the user config file.
