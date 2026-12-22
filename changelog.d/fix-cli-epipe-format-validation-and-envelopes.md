### Changed

- **`fallow audit --decisions` prints the human decision list on stdout.** Earlier versions wrote the list to stderr, so `--output-file` wrote an empty file. `--quiet` no longer hides the list.
- **`--help` and `--version` with `--format json` print a success document.** The document has `kind: "help"` or `kind: "version"` and `exit_code: 0`. It no longer has `error: true`. `docs/output-schema.json` describes it as `InfoOutput`. The help of `similar-code` and of the `security` subcommands uses the same document.

### Fixed

- **Setup, config, explain and impact commands no longer panic on a closed stdout pipe.** `fallow explain unused-export | true` exited with code 101. These commands now keep their exit code.
- **More commands reject an output format that they cannot write.** `audit --decisions`, `config plugins`, `config rule-pack list` and `setup recommend` accept `human` and `json`. `fix` accepts `human`, `json` and `github-summary`. Each other format exits with code 2.
- **An unknown `FALLOW_FORMAT` value exits with code 2.** The error lists the valid formats. An empty value still counts as unset, and `--format` still overrides the variable.
- **A nested command group without a subcommand prints a JSON error with `--format json`.** `fallow config cache`, `fallow config baselines`, `fallow config rule-pack` and `fallow setup hooks` wrote only text to stderr.
- **More JSON reports have `kind` and `exit_code`.** This applies to `telemetry status`, `telemetry inspect`, `feedback` and `setup hooks status`.
- **Help, version and argument errors read each short format form.** `-f=json`, `-qfjson` and `-qf json` now select JSON, for example in `fallow -qfjson --version`. Earlier versions printed human text.
