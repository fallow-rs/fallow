### Fixed

- **`unused-file` no longer reports files that a script imports from its
  folder with `path.join`.** `import(path.join(DIR, file))` now credits the
  files of `DIR`, the same as an import of `./${file}`, when `DIR` is a path
  below the directory of the script. A `dirname` that is imported by name from
  `node:path` also gives that directory.
  (Closes [#8097](https://github.com/fallow-rs/fallow/issues/8097))
