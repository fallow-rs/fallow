### Fixed

- **The files that Nitro 2 loads by convention are entry points.** Fallow
  reported files in `plugins/`, `modules/`, `utils/` and `tasks/` as unused in a
  `nitropack` project. It now reads these directories in `srcDir` and in each
  `scanDirs` directory.
  (Closes [#7312](https://github.com/fallow-rs/fallow/issues/7312))
- **The directories of the Nitro `imports.dirs` option are read.** This is also
  true for `nitro.imports.dirs` in a Nuxt config.
- **A Nuxt `imports.dirs` value such as `stores/*` also selects the files in
  `stores/`.** Fallow looked only one directory deeper and reported these files
  as unused.
