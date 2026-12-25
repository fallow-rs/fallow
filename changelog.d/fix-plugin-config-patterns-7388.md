### Fixed

- **`fallow dead-code` knows every config file name that the current versions of 11 tools read.** Before, fallow reported these config files, or the files and packages that only the config names. (Closes [#7388](https://github.com/fallow-rs/fallow/issues/7388)) The new names are:
  - Biome: `.biome.json` and `.biome.jsonc`
  - commit-and-tag-version: `.versionrc.mjs`
  - commitlint: `commitlint.config.{mts,cts}` and `.commitlintrc.{mjs,ts,mts,cts}`
  - Cypress: `cypress.config.{mts,cts}`
  - Danger: `dangerfile.mts` and `Dangerfile.{js,ts,mjs,mts}`
  - dependency-cruiser: `.dependency-cruiser.{ts,mts,cts}`
  - Docusaurus: `docusaurus.config.{cjs,mts,cts}`
  - Drizzle: `drizzle.config.json`
  - Electron Forge: `forge.config.{mjs,mts,cts}`
  - electron-vite: `electron.vite.config.{cjs,mts,cts}`
  - Jest: `jest.config.{mts,cts}`, also in a directory that `projects` names
  - lint-staged: `lint-staged.config.{mts,cts}` and `.lintstagedrc.{mts,cts}`
