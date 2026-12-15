### Added

- **Add a built-in `vite-ruby` plugin for Rails and Vite Ruby projects.** The plugin activates on `vite-plugin-ruby` or `vite-plugin-rails`, reads `config/vite.json` (`sourceCodeDir`, `entrypointsDir`, `additionalEntrypoints`, and `ssrBuildEnabled` across `"all"` and environment blocks), marks `config/vite.json` and `config/vite.rb` as used, and maps `~/` and `@/` aliases to `sourceCodeDir`. (Closes [#6655](https://github.com/fallow-rs/fallow/issues/6655))
