### Performance

- **SARIF reports of `fallow dead-code` use less memory.** Fallow writes each
  SARIF result directly to the output and keeps no list of all results. With
  `--no-cache`, SARIF and CodeClimate reports of a full `fallow` run use less
  memory too. When a full run writes its cache, the memory stays the same. The
  report bytes do not change.

### Fixed

- A report that cannot be written no longer destroys the file at its path.
  When a write to `--output-file` or `--sarif-file` fails, for example on a
  full disk, the file keeps its old content. Before, it was empty or held the
  first part of the report.
- `--output-file` can name an analyzed source file. The analysis now reads the
  source before the report replaces it.
