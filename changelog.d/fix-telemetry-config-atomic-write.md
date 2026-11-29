### Fixed

- **`fallow telemetry status` no longer reports a mixed state while another process changes the telemetry setting.** Fallow now writes `telemetry.json` to a temporary file and renames it over the old file, so a reader sees the old file or the new file, never a partial file. `telemetry status` now reads the file one time, so `state`, `source` and `explicit_decision` always come from the same file. A rewrite keeps the file mode and a symlink to the file.
  (Closes [#5508](https://github.com/fallow-rs/fallow/issues/5508))
