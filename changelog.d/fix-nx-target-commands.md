### Fixed

- **`fallow dead-code` reads more commands of Nx targets.** It now reads a command that runs from the workspace root or from another `cwd`. It also reads a target with only a `command`, a project without a `package.json`, and `nx.targets` in `package.json`.
- **`fallow dead-code` credits the modules that Nx target options name.** Examples are `webpackConfig`, `esbuildConfig`, `additionalEntryPoints`, `fileReplacements`, `polyfills` and `transformers`. Fallow reads only the options that the executor of the target supports.
- **`fallow watch` and the language server run again after an edit to `project.json` or `nx.json`.** They kept the old result until another file changed.
