### Added

- **The language server can run only in projects with a Fallow config file.** Set the `requireConfigFile` initialization option to `true`. The server then publishes no diagnostics while the workspace has no config file that the CLI finds, such as `.fallowrc.json` or `fallow.toml`, and no `configPath`. A created config file starts the diagnostics, and a removed config file clears them. In Zed, set `lsp.fallow.initialization_options.requireConfigFile`. The option is off by default.
  (Closes [#3036](https://github.com/fallow-rs/fallow/issues/3036))
  Thanks [@cloud-walker](https://github.com/cloud-walker) for the report.
