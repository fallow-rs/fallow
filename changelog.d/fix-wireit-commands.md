### Fixed

- **`fallow dead-code` and `fallow fix` read the commands of wireit.** A script
  such as `"build": "wireit"` keeps its command in `wireit.build.command`. Fallow
  did not read it, so it reported the packages that only this command runs as
  unused, and `fallow fix` removed them. Fallow now treats such a command as the
  same command in `scripts`: it credits the packages, the files that the command
  starts, and the source of build output that it runs. `fallow fix` keeps a
  dependency whose binary such a command names. In production mode, only the
  packages of entries with a production script name count.
