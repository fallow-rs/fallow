### Fixed

- **Keep multi-line quoted strings joined when reading shell helper scripts.**
  `script_file_commands` in `fallow-core` now tracks open single and double quotes across lines instead of splitting each line into a separate command.
  Lines inside multi-line `awk '...'` or `printf '...'` strings no longer produce invalid entry-pattern warnings or false entry points.
  (Closes [#6478](https://github.com/fallow-rs/fallow/issues/6478))
