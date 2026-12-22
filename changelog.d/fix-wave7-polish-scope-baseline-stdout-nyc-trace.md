### Fixed

- **A scope path with a `..` part no longer gives an empty report.**
  `fallow dead-code src/api/../lib` now gives the same report as
  `fallow dead-code src/lib`. This applies to each command that accepts a
  positional `PATH`.
  (Closes [#7176](https://github.com/fallow-rs/fallow/issues/7176))
- **Baseline errors name the baseline file.** `fallow dead-code`,
  `fallow health` and `fallow duplication` now show the path of a `--baseline`
  file that they cannot use.
  (Closes [#7178](https://github.com/fallow-rs/fallow/issues/7178))
- **`--trace-dependency` explains the `vue` and `svelte` runtime credit.** A
  reachable `.vue` or `.svelte` file credits its framework package. The trace
  now counts the package as used, gives the reason `component-runtime`, and
  names the component file. Before, the trace showed the package as unused.
- **`fallow setup agent status` no longer panics when the reader closes the
  pipe.** The human report now uses the same output path as other reports.
