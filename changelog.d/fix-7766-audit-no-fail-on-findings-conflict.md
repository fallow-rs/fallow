### Fixed

- **`fallow` no longer panics in debug builds on unknown subcommands with trailing flags.** `fallow nope -- --version` and similar invocations now exit 2 and report the unrecognized subcommand `nope` without triggering a clap debug assertion. (Closes [#7766](https://github.com/fallow-rs/fallow/issues/7766))
- **`fallow` rejects global `--fail-on-findings` or `--ci` before `audit --no-fail-on-findings` with exit 2.** The conflict now applies regardless of whether `--fail-on-findings` or `--ci` appears before or after `audit`.
