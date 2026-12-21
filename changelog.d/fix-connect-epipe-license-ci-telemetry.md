### Fixed

- **`fallow-connect` commands no longer panic on broken stdout or stderr pipes.** `telemetry status`, `telemetry inspect`, `license status`, `feedback`, and `cloud logout` now handle `BrokenPipe` cleanly and preserve their intended exit codes.
- **`fallow license status --format json` now matches the process exit code.** The JSON envelope emits `"exit_code": 3` when a license is missing or past the grace window, instead of `0`.
- **Missing CI provider tokens now exit 2 instead of 7.** `fallow ci` subcommands treat missing `GH_TOKEN`, `GITHUB_TOKEN`, or `GITLAB_TOKEN` values as local setup errors while keeping exit 7 for provider lookup failures and exit 0 for dry-run reconciliation.
- **`fallow license activate` now rejects passing both a positional JWT and `--from-file`.** Conflicting license token sources fail argument parsing with exit code 2.
- **`fallow cloud login` now validates verification URLs and respects `--quiet`.** Device-flow login rejects non-HTTP(S), userinfo, non-loopback HTTP, or mismatched-host URLs before display, and suppresses the waiting progress line under `--quiet`.
- **`fallow telemetry` no longer overwrites corrupt or newer-schema config files.** Explicit `enable` and `disable` commands return an error instead of clobbering invalid JSON or unsupported `schema_version` files, automatic prompts skip writes, and updates preserve unknown JSON fields.
