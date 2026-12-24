### Fixed

- **`fallow fix --plan` reads a plan that Windows PowerShell 5.1 wrote.** In
  that shell, `>` writes UTF-16 with a byte order mark, and Fallow refused the
  file. The command now reads UTF-8 and UTF-16 plans with a byte order mark.
  Fallow still compares the plan with the project before it writes a file.
  (Closes [#7399](https://github.com/fallow-rs/fallow/issues/7399).)
