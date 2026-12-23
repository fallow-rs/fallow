### Added

- **`fallow config show --files` lists the config files that Fallow loads.** The command prints JSON with `kind: "config-files"`: the config file, then each `extends` target of the chain. A local file has its path, each symbolic link of that path and the real file. A package or a remote `https://` entry has its type and no local path. The `absent` array has each path where Fallow looked first and found no file. The command does not start an analysis. (Refs [#7350](https://github.com/fallow-rs/fallow/issues/7350))

### Changed

- **A change of a file that `extends` loads now shows the dead-code baseline drift in the pull request.** The GitHub Action and the GitLab template limited the analysis to the changed files when only a parent config changed, for example `./config/base.json`. The run passed, although the change added findings in other files. Both now treat such a file, and each symbolic link to it, as the Fallow config. A job that passed before can exit 1. A change of an installed package or of a remote config still keeps the automatic scope. (Closes [#7350](https://github.com/fallow-rs/fallow/issues/7350))
- **The GitHub Action and the GitLab template print a warning when Fallow cannot list its config files.** The analysis then covers the whole project, because a change of the config is possible. This applies to each run that compares a dead-code baseline with a Fallow version before 4.1. To keep the automatic scope, use Fallow 4.1 or later. (Refs [#7350](https://github.com/fallow-rs/fallow/issues/7350))
