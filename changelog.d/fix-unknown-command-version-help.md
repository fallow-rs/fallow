### Fixed

- **Unknown commands before `--version` or `--help` now exit with code 2.** `fallow <word> --version` (`-V`, `-v`) and `fallow <word> --help` (`-h`) now reject an unrecognized command word instead of printing the root version or help and exiting 0. (Closes [#7756](https://github.com/fallow-rs/fallow/issues/7756))
