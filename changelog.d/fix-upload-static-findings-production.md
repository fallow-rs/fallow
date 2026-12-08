### Fixed

- **`fallow coverage upload-static-findings` now reads the global `--production` and `--no-production` flags.** Before, the command accepted the flags and ignored them, and read production mode from the config file only. With `--production`, the uploaded findings now come from production-mode analysis, which leaves out test, story and dev files.
