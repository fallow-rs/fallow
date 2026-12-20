### Added

- **`fallow migrate v4` names the commands that report or gate differently in version 4.** A `fallow dead-code` call no longer checks import cycles, boundary violations and policy violations. The migration prints the `fallow architecture` command that keeps these checks, with the options of the original call. A bare `fallow` call with a machine format such as `json` or `sarif` exited 0 in version 3. It now exits 1 when a finding fails a gate, and the migration names `--no-findings-gate`. Each note has the file and line. The migration does not change these commands.
