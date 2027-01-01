### Fixed

- **`--fail-on-findings` fails a run with a `write-outside-transaction` warning.** The report showed the finding as an error, but the run exited with code 0. The `--ci` flag uses the same gate and had the same problem.
- **`unused-server-action` reports findings when `unused-export` is `off`.** Before, `"unused-export": "off"` in the top-level `rules` also stopped `unused-server-action`, without a message. A Next.js project with that config can now get `unused-server-action` findings, which are warnings by default. To keep the earlier result, set `unused-server-action` to `off`.
- **`--fail-on-findings` shows `untested-file` and `untested-export` findings as errors.** These findings failed the run, but the report still showed them as warnings. Other health findings already changed to errors.
