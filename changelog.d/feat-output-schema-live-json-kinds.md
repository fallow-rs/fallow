### Added

- **Validate the setup and maintenance reports against the output schema.** `docs/output-schema.json` and the TypeScript types now describe the JSON reports of `guard`, `feedback`, `migrate v4`, `setup agent`, `setup hooks` and `setup recommend`. They also describe the reports of `config`, `license`, `cloud` and `telemetry`. `docs/backwards-compatibility.md` lists the JSON documents outside the schema.
- **Identify the result of `telemetry enable` and `telemetry disable`.** The JSON report now has the `kind` `telemetry-enable` or `telemetry-disable`, a `schema_version` and an `exit_code`. The `telemetry` object does not change.
