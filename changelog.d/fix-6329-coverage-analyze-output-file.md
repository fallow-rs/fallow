### Fixed

- **`fallow coverage analyze` now writes its report to the file of `--output-file`.** The help listed the option, but the command line failed with exit 2. The command now writes the JSON or the human report to the file, and stdout stays empty. The other `coverage` subcommands still reject the option. ([#6329](https://github.com/fallow-rs/fallow/issues/6329))
