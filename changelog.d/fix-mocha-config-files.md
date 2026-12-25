### Fixed

- **Mocha config files and `package.json` `mocha` sections now credit their test files, setup files, and loaded packages.** Fallow parses `.mocharc.yml` and `.mocharc.yaml` alongside JSON and JavaScript configs, reads `spec`, `exclude`, `file`, `require`, `node-option`, `reporter`, and `ui`, and credits local setup modules as well as npm packages.
  (Closes [#7434](https://github.com/fallow-rs/fallow/issues/7434))
