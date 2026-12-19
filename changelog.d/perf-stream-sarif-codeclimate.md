### Performance

- **SARIF reports of `fallow dead-code` use less memory.** Fallow writes each
  SARIF result directly to the output and keeps no list of all results. With
  `--no-cache`, SARIF and CodeClimate reports of a full `fallow` run use less
  memory too. When a full run writes its cache, the cache write sets the peak
  and the memory stays the same. The report bytes do not change.

### Fixed

- A report file never holds a cut report. When a write to `--output-file` or
  `--sarif-file` fails, for example on a full disk, the file is empty. Before,
  it could hold the first part of the report.
