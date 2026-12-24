### Added

- **`fallow dead-code` no longer reports Figma Code Connect files as unused.**
  The new plugin reads the globs in `figma.config.json`. It keeps a matched
  file only when the file has a `figma.connect()` call or is a template that
  starts with a directive such as `// url=`. An unused component that a broad
  glob matches stays reported. A script that runs `figma connect` now credits
  `@figma/code-connect`, also before an install.
  (Closes [#7217](https://github.com/fallow-rs/fallow/issues/7217))
- **`fallow dead-code` no longer reports `liveblocks.config.ts` as unused.** The
  new plugin applies when the project root or a workspace declares a
  `@liveblocks/*` package. An unused export of the file stays reported.
  (Closes [#7235](https://github.com/fallow-rs/fallow/issues/7235))
- **`fallow dead-code` no longer reports the plugins of the `auto` release tool
  that the config names.** The new plugin maps a short name such as
  `first-time-contributor` to `@auto-it/first-time-contributor`. A plugin
  package that the config does not name stays reported.
  (Closes [#7236](https://github.com/fallow-rs/fallow/issues/7236))
- **`fallow dead-code` no longer reports `taze.config.ts` as unused** when the
  project declares `taze`.
