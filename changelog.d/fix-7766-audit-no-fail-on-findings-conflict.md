### Fixed

- **`fallow` no longer panics in debug builds on unknown subcommands.** Removed invalid global-flag `conflicts_with_all` targets from `audit --no-fail-on-findings` and enforced `--fail-on-findings` and `--ci` conflicts after parsing. (Closes [#7766](https://github.com/fallow-rs/fallow/issues/7766))
