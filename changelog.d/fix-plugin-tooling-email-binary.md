### Added

- **`fallow dead-code --trace-dependency` now reports active plugins that list a package as tooling without evidence of use.** JSON output adds the optional `tooling_without_evidence` array of plugin names and omits it when empty. Human output names each matching plugin. It tells the user to add a config file, script, CI workflow, or git hook for the tool.

### Fixed

- **Fallow now maps the `email` binary to `react-email` when `node_modules` is absent.** Before, Fallow credited an `email dev` script to a package named `email`. Fallow then reported `react-email` as unused. It did not credit tooling dependencies of a plugin that `react-email` enables, such as `@react-email/ui`. Fallow now credits `react-email` and the tooling dependencies of its plugin. Thanks [@viclafouch](https://github.com/viclafouch) for the report. (Closes [#6219](https://github.com/fallow-rs/fallow/issues/6219))
