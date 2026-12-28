### Added

- **`fallow dead-code --production --performance` reports the test-side import scan as its own stage.**
  The human table shows a `test-side scan` row, and the JSON timings include `test_side_scan_ms` plus a `test_side_scan` span under `pipeline`.
  The `(other)` row previously hid this time.

### Performance

- **`fallow dead-code --production` reuses production work during the test-side import scan.**
  The scan now reuses the production walk's excluded files, parsed production modules, and unchanged import resolutions instead of repeating a full second analysis.
  It keeps its cache isolated under `test-side-scan/`, and findings and test-importer details stay identical.
