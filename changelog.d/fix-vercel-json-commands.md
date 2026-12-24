### Fixed

- **Fallow reads the command fields of a Vercel config.** Fallow reported a
  script as an unused file when only the `ignoreCommand`, `installCommand`,
  `buildCommand` or `devCommand` of `vercel.json` ran it. It now reads these
  commands, also in `vercel.ts`, as it reads the scripts of `package.json`.
  (Closes [#7210](https://github.com/fallow-rs/fallow/issues/7210))
