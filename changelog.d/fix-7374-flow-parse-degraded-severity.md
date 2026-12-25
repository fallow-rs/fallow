### Fixed

- **Downgrade Flow-caveated dead-code findings to `warn`, detect Flow syntax, and summarize repeated Flow parse errors on stderr.**
  When a `.js` file with Flow syntax fails to parse, affected dead-code findings carrying `incomplete-file-analysis` or `incomplete-import-graph` caveats now report `warn` unless `--fail-on-findings` or `--ci` promotes warnings.
  Generic syntax errors, skipped large files, and hidden folders keep full severity.
  Fallow identifies Flow syntax from `@flow` pragmas, `.flowconfig`, or Flow packages in `package.json`, and collapses multiple Flow `source-parse-degraded` stderr warnings into one summary line.
  (Closes [#7374](https://github.com/fallow-rs/fallow/issues/7374))
