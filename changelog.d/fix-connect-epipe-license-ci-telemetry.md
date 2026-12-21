### Fixed

- **`fallow-connect` commands no longer panic on broken stdout or stderr pipes.** `telemetry`, `license`, `feedback`, `cloud`, and error output handle `BrokenPipe` cleanly and keep their intended exit codes.
- **`fallow license status --format json` now matches the process exit code.** The JSON envelope emits `"exit_code": 3` when a license is missing or past the grace window, instead of `0`.
- **Missing CI provider tokens now exit 2 instead of 7.** `fallow ci` commands treat missing or blank `GH_TOKEN`, `GITHUB_TOKEN`, or `GITLAB_TOKEN` values as setup errors. Provider lookup failures still exit 7, and dry-run reconciliation still exits 0.
- **`fallow license activate` now rejects passing both a positional JWT and `--from-file`.** Conflicting license token sources fail argument parsing with exit code 2.
- **`fallow cloud login` now validates verification URLs and respects `--quiet`.** Login rejects non-HTTP(S), userinfo, non-loopback HTTP, invalid ports, backslashes, or mismatched hosts before display. `--quiet` suppresses the waiting progress line.
- **`fallow telemetry` no longer overwrites corrupt or newer-schema config files.** Explicit `enable` and `disable` commands return an error on invalid JSON, duplicate keys, or unsupported `schema_version` files. Automatic prompts skip writes, and updates preserve unknown JSON fields.
