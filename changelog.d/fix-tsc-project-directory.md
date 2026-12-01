### Fixed

- **`fallow dead-code` no longer reports the files that a `tsc -p <project>` script type-checks.** Fallow now reads the project argument of `tsc` and `tsgo`: `-p`, `--project`, the `=` forms, and the positional projects of `-b` and `--build`. A directory path reads its `tsconfig.json`. The files that the `include` and `files` of that config select are entry points, without the files of its `exclude`. This applies only to a type-check project in a subdirectory. A config in the package root, a config in a named package, and a config that builds output (`outDir`, `composite`, `declaration` or `emitDeclarationOnly`) add no entry points. A pattern outside the config directory adds no entry point.
  (Closes [#5627](https://github.com/fallow-rs/fallow/issues/5627))
