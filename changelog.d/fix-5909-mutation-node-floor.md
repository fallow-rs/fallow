### Changed

- **`fallow mutation` now needs Node.js 22.23.0 or later for `node-test`.** The `node-test` runner now accepts Node.js `>=22.23.0 <27.0.0` instead of 22.18.0 and later. On Node.js 22.18 to 22.22, `fallow mutation` and `fallow mutation inspect --replay` stop before the run with exit code 2 and `FALLOW_MUTATION_RUNNER_UNSUPPORTED`. Those Node.js versions break CommonJS `require` for JSON files, `require.cache`, `require.extensions`, and tsx files in child processes with async loader hooks. Install Node.js 22.23.0 or a later version below 27.0.0 for the upstream fix (nodejs/node#57327).
  (Closes [#5909](https://github.com/fallow-rs/fallow/issues/5909))
