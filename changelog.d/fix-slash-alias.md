### Fixed

- **`fallow dead-code` now resolves imports through an alias that starts with `/`.**
  A Vite alias such as `/@` did not apply to an import in a script file or to a
  script of an HTML page, and a tsconfig `paths` pattern such as `/@/*` did not
  apply to an import in a script file.
  Fallow reported the import as unresolved, and `fallow fix` removed `export`
  keywords that other files need. A file that a root
  directory gives for the import, or `public` for an HTML page, still goes
  before an alias.
