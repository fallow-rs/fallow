### Fixed

- **`fallow dead-code` no longer reports the Nitro server entry and the files in Nitro scan directories as unused.** The Nitro plugin finds `server.<ext>` and `server.node.<ext>` in the same order as Nitro 3. It reads `serverDir`, `serverEntry`, `scanDirs` and the modules that `nitro.config.*` names, also from a JSON config. Files that Nitro does not load stay reportable, for example `modules/foo/helper.ts` or a file in a disabled scan directory. A root server entry now also shows that the production output is bundled, so `dev-dependencies-in-production` does not report its devDependencies.
  (Closes [#6821](https://github.com/fallow-rs/fallow/issues/6821))
