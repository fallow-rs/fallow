### Fixed

- **`fallow config rule-pack init` in a package adds a path that the repository config can load.** The `rulePacks` entry, the message and the manual snippet now show the path from the directory of the config file. Before, each later run exited 2 because the entry named a file that does not exist. The globs of the created pack also start with the package path. (Closes [#7515](https://github.com/fallow-rs/fallow/issues/7515))
