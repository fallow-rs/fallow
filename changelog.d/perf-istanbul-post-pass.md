### Added

- **`fallow health --performance` reports the coverage load time.** The timing
  table has a `coverage` row, and the JSON timings have a `coverage_ms` field.
  The `(other)` row held this time before.

### Performance

- **`fallow health --coverage` processes Istanbul coverage maps faster.** Fallow
  now processes the files of a map in parallel. It assigns statements to
  functions with a sorted sweep instead of a scan of every function. The report
  does not change.
