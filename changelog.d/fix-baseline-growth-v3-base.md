### Fixed

- **`--fail-on-baseline-growth` works in the pull request that migrates to version 4.** The base branch still has the version 3 baseline there, so the gate exited 2 and named a command that could not help. The gate now compares the version 4 baseline with the version 3 file. Version 3 counts health findings for each file by default, so the gate adds the counts of the functions for each file. When a base file is too old to compare, the error names the steps for that pull request. (Closes [#7386](https://github.com/fallow-rs/fallow/issues/7386))
